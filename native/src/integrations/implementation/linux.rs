use std::collections::{HashMap, HashSet};
use std::convert::TryInto;
use std::fmt::Write as FmtWrite;
use std::fs::{File, copy, create_dir_all, read_dir, remove_file, symlink_metadata, write};
use std::io::Write as IoWrite;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use glob::glob;
use image::imageops::{Lanczos3, overlay};
use image::{DynamicImage, GenericImageView, RgbaImage};
use log::{debug, error, warn};
use reqwest::blocking::Client;
use resvg::usvg::{Options, Tree};
use url::Url;
use web_app_manifest::resources::IconResource;
use web_app_manifest::types::{ImagePurpose, ImageSize};

use crate::components::site::Site;
use crate::integrations::categories::XDG_CATEGORIES;
use crate::integrations::utils::{download_icon, normalize_category_name, prepare_icon};
use crate::integrations::{IntegrationInstallArgs, IntegrationUninstallArgs};
use crate::utils::sanitize_string;

const BASE_DIRECTORIES_ERROR: &str = "Failed to determine base system directories";
const CONVERT_ICON_URL_ERROR: &str = "Failed to convert icon URL";
const CONVERT_SHORTCUT_URL_ERROR: &str = "Failed to convert shortcut URL";
const DOWNLOAD_ICON_ERROR: &str = "Failed to download icon";
const PROCESS_ICON_ERROR: &str = "Failed to process icon";
const LOAD_ICON_ERROR: &str = "Failed to load icon";
const SAVE_ICON_ERROR: &str = "Failed to save icon";
const CREATE_ICON_DIRECTORY_ERROR: &str = "Failed to create icon directory";
const CREATE_ICON_FILE_ERROR: &str = "Failed to create icon file";
const CREATE_APPLICATION_DIRECTORY_ERROR: &str = "Failed to create application directory";
const WRITE_APPLICATION_FILE_ERROR: &str = "Failed to write application file";
const COPY_STARTUP_ENTRY_ERROR: &str = "Failed to copy startup entry";

/// Raster icon sizes that have a directory in the hicolor icon theme.
/// Icons in directories that the theme does not list are ignored.
const ICON_SIZES: [u32; 13] = [16, 22, 24, 32, 36, 48, 64, 72, 96, 128, 192, 256, 512];

//////////////////////////////
// Utils
//////////////////////////////

/// Update system's application cache.
#[rustfmt::skip]
fn update_application_cache(data: &Path) {
    let _ = Command::new("touch").arg(data.join("icons")).arg(data.join("icons/hicolor")).spawn();
    let _ = Command::new("update-desktop-database").arg(data.join("applications")).spawn();
    let _ = Command::new("update-mime-database").arg(data.join("mime")).spawn();
    let _ = Command::new("gtk-update-icon-cache").spawn();
    let _ = Command::new("xdg-desktop-menu").arg("forceupdate").spawn();
}

//////////////////////////////
// Implementation
//////////////////////////////

#[derive(Debug, Clone)]
struct SiteIds {
    pub name: String,
    pub description: String,
    pub ulid: String,
    pub classid: String,
}

impl SiteIds {
    pub fn create_for(site: &Site) -> Self {
        let name = site.name();
        let description = site.description();
        let ulid = site.ulid.to_string();
        let classid = format!("FFPWA-{ulid}");
        Self { name, description, ulid, classid }
    }
}

/// Obtain and process icons from the icon list.
///
/// All supported icons from the icon list are downloaded and stored to
/// the correct locations to comply with the Icon Theme Specification.
///
/// All SVG icons are directly stored as `scalable` or `symbolic` icons,
/// and other supported icons are converted to PNG and then stored. Raster
/// icons are fitted to a square size from [`ICON_SIZES`] using [`fit_icon`],
/// and icons that already have a supported size take precedence over them.
///
/// All icons are prepared before any of them is stored, and the required 48x48
/// icon is stored first, so other installed icons are only replaced once it is
/// stored. Once all icons are stored, other icons stored by a previous call for
/// the same ID are removed, so icons in sizes that are not provided anymore do
/// not take precedence.
///
/// The 48x48 icon has to exist as required by the Icon Theme Specification.
/// In case it is not provided by the icon list, it is obtained using
/// the [`prepare_icon`] function.
///
/// # Parameters
///
/// - `id`:    An icon ID, consisting from the web app ID and shortcut ID.
/// - `name`:  A web app or shortcut name. Used to generate a fallback icon.
/// - `icons`: A list of available icons for the web app or shortcut.
/// - `data`:  A path to the XDG data directory.
/// - `client`: An instance of a blocking HTTP client.
///
fn store_icons(
    id: &str,
    name: &str,
    icons: &[IconResource],
    data: &Path,
    client: &Client,
) -> Result<()> {
    // Icons are prepared first and stored afterwards, so installed icons
    // are only replaced once the required 48x48 icon is available
    let mut prepared: HashMap<PathBuf, PreparedIcon> = HashMap::new();

    // Whether any icon from the list failed to be processed
    let mut failed = false;

    // Download and prepare all icons
    for icon in icons {
        // Wrapped into a closure to emulate currently unstable `try` blocks
        let mut process = || -> Result<()> {
            // Only icons with absolute URLs can be used
            let url: Url = icon.src.clone().try_into().context(CONVERT_ICON_URL_ERROR)?;
            debug!("Processing icon {url}");

            // Download icon and get its content type
            let (content, content_type) =
                download_icon(url, client).context(DOWNLOAD_ICON_ERROR)?;

            if content_type == "image/svg+xml" {
                // SVG icons must contain "any" or "monochrome" type
                let purposes = [ImagePurpose::Any, ImagePurpose::Monochrome];
                if !purposes.iter().any(|purpose| icon.purpose.contains(purpose)) {
                    return Ok(());
                }

                // SVG icons are stored as they are, but they must be valid to replace other icons
                // Prevent resolving external resources, as icons come from websites
                let mut options = Options::default();
                options.image_href_resolver.resolve_string =
                    Box::new(move |_: &str, _: &Options| None);
                Tree::from_data(&content, &options).context(LOAD_ICON_ERROR)?;

                // Scalable (normal SVG) icons can be directly saved into the correct directory
                if icon.purpose.contains(&ImagePurpose::Any) {
                    let filename = data.join(format!("icons/hicolor/scalable/apps/{id}.svg"));

                    debug!("Saving as scalable icon");
                    prepared.insert(filename, PreparedIcon::Vector(content.clone()));
                }

                // Symbolic (monochrome SVG) icons can be directly saved into the correct directory
                if icon.purpose.contains(&ImagePurpose::Monochrome) {
                    let filename =
                        data.join(format!("icons/hicolor/symbolic/apps/{id}-symbolic.svg"));

                    debug!("Saving as symbolic icon");
                    prepared.insert(filename, PreparedIcon::Vector(content.clone()));
                }

                return Ok(());
            }

            // Raster icons must contain "any" type
            // Symbolic raster icons are not supported by DEs
            if !icon.purpose.contains(&ImagePurpose::Any) {
                return Ok(());
            }

            // Raster icons need to be processed (converted to PNG) using the `image` crate
            debug!("Processing as raster icon");
            let img = image::load_from_memory(&content).context(LOAD_ICON_ERROR)?;
            let original = img.dimensions();
            let img = fit_icon(img);
            let size = img.dimensions();

            let filename = data.join(format!("icons/hicolor/{}x{}/apps/{id}.png", size.0, size.1));

            // Icons that already have a supported size take precedence over fitted icons
            let exact = size == original;
            if !exact && matches!(prepared.get(&filename), Some(PreparedIcon::Raster(_, true))) {
                debug!("Skipping fitted icon, as an icon with the exact size exists");
                return Ok(());
            }

            prepared.insert(filename, PreparedIcon::Raster(img, exact));
            Ok(())
        };

        // Process the icon and catch errors
        if let Err(error) = process().context(PROCESS_ICON_ERROR) {
            error!("{error:?}");
            warn!("Falling back to the next available icon");
            failed = true;
        }
    }

    // When all icons from the list failed, installed icons are kept and only the
    // required icon is stored, as they were not replaced by the new icons
    let replaced = !failed || !prepared.is_empty();

    // We need to create 48x48 icon to comply with the specification
    // Use the first working icon from the normalized list
    let required = data.join(format!("icons/hicolor/48x48/apps/{id}.png"));
    let required_icon = match prepared.remove(&required) {
        Some(icon) => icon,
        None => {
            warn!("No required 48x48 icon is provided");
            warn!("Generating it from other available icons");

            // Raster icons keep their aspect ratio when resized, so they also need to be fitted
            let size = &ImageSize::Fixed(48, 48);
            let img = prepare_icon(icons, name, size, client)?;
            PreparedIcon::Raster(fit_icon(img), true)
        }
    };

    // Store the required icon first, so other icons are only replaced once it is stored
    required_icon.save(&required)?;

    // Store all other icons
    for (filename, icon) in &prepared {
        if let Err(error) = icon.save(filename).context(PROCESS_ICON_ERROR) {
            error!("{error:?}");
            warn!("Falling back to the next available icon");
        }
    }

    // Remove icons from previous calls, as the new icons may have different sizes
    if replaced {
        let mut current: HashSet<PathBuf> = prepared.into_keys().collect();
        current.insert(required);
        remove_stale_icons(id, data, &current);
    } else {
        warn!("Keeping previously stored icons, as no icon could be processed");
    }

    Ok(())
}

/// An icon that is prepared to be stored.
enum PreparedIcon {
    /// SVG icon content, stored as it is.
    Vector(Vec<u8>),

    /// Raster icon and whether it had a supported size before fitting.
    Raster(DynamicImage, bool),
}

impl PreparedIcon {
    /// Store the icon to the path, creating its directory if needed.
    fn save(&self, path: &Path) -> Result<()> {
        let directory = path.parent().context(CREATE_ICON_DIRECTORY_ERROR)?;
        create_dir_all(directory).context(CREATE_ICON_DIRECTORY_ERROR)?;

        match self {
            Self::Vector(content) => {
                let mut file = File::create(path).context(CREATE_ICON_FILE_ERROR)?;
                file.write_all(content).context(SAVE_ICON_ERROR)
            }
            Self::Raster(img, _) => img.save(path).context(SAVE_ICON_ERROR),
        }
    }
}

/// Fit a raster icon into a square size from [`ICON_SIZES`].
///
/// The largest size that is not larger than the longest side of the icon is used
/// (or the smallest size for smaller icons). Icons are scaled to fit that size,
/// keeping their aspect ratio, and non-square icons are centered on a transparent
/// background. Icons that already have a supported square size are not changed.
fn fit_icon(img: DynamicImage) -> DynamicImage {
    let (width, height) = img.dimensions();
    let longest = width.max(height);
    let size = ICON_SIZES.into_iter().rfind(|&size| size <= longest).unwrap_or(ICON_SIZES[0]);

    if (width, height) == (size, size) {
        return img;
    }

    debug!("Fitting {width}x{height} icon into {size}x{size}");
    let resized = img.resize(size, size, Lanczos3).into_rgba8();
    let x = (size - resized.width()) / 2;
    let y = (size - resized.height()) / 2;

    let mut canvas = RgbaImage::new(size, size);
    overlay(&mut canvas, &resized, x.into(), y.into());
    DynamicImage::ImageRgba8(canvas)
}

/// Remove icons that [`store_icons`] stores for this icon ID, except the current icons.
fn remove_stale_icons(id: &str, data: &Path, current: &HashSet<PathBuf>) {
    let Ok(directories) = read_dir(data.join("icons/hicolor")) else {
        return;
    };

    let names = [format!("{id}.png"), format!("{id}.svg"), format!("{id}-symbolic.svg")];
    for directory in directories.filter_map(Result::ok) {
        // Symbolic links are not followed, as they may point to current icons or outside icons
        if !directory.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }

        let apps = directory.path().join("apps");
        if !symlink_metadata(&apps).is_ok_and(|metadata| metadata.is_dir()) {
            continue;
        }

        for name in &names {
            let path = apps.join(name);
            if !current.contains(&path) {
                let _ = remove_file(path);
            }
        }
    }
}

fn remove_icons(classid: &str, data: &Path) {
    let directory = data.display().to_string();
    let pattern = format!("{directory}/icons/hicolor/*/apps/{classid}*");

    if let Ok(paths) = glob(&pattern) {
        for path in paths.filter_map(Result::ok) {
            let _ = remove_file(path);
        }
    }
}

fn create_desktop_entry(
    args: &IntegrationInstallArgs,
    ids: &SiteIds,
    exe: &str,
    data: &Path,
) -> Result<()> {
    // Process some known manifest categories and reformat them into XDG names
    let mut categories = vec![];
    for category in args.site.categories() {
        // Normalize category name for easier matching
        let category = normalize_category_name(&category);

        // Get the mapped XDG category based on the site categories
        if let Some(category) = XDG_CATEGORIES.get(&category) {
            categories.extend_from_slice(category);
        }
    }
    categories.sort_unstable();
    categories.dedup();

    // Get the .desktop filename in the applications directory
    let directory = data.join("applications");
    let filename = directory.join(format!("{}.desktop", ids.classid));

    // Store entry data
    let mut entry = format!(
        "[Desktop Entry]
Type=Application
Version=1.4
Name={name}
Comment={description}
Keywords={keywords};
Categories=GTK;{categories};
Icon={icon}
Exec={exe} site launch {id} --protocol %u
Actions={actions}
MimeType={protocols}
Terminal=false
StartupNotify=true
StartupWMClass={wmclass}
",
        id = ids.ulid,
        name = ids.name,
        description = ids.description,
        keywords = args.site.keywords().join(";"),
        categories = categories.join(";"),
        actions = (0..args.site.manifest.shortcuts.len()).fold(String::new(), |mut output, i| {
            let _ = write!(output, "{i};");
            output
        }),
        protocols = args.site.config.enabled_protocol_handlers.iter().fold(
            String::new(),
            |mut output, protocol| {
                let _ = write!(output, "x-scheme-handler/{};", sanitize_string(protocol));
                output
            }
        ),
        icon = ids.classid,
        wmclass = ids.classid,
        exe = exe,
    );

    // Store all shortcuts
    for (i, shortcut) in args.site.manifest.shortcuts.iter().enumerate() {
        let name = sanitize_string(&shortcut.name);
        let url: Url = shortcut.url.clone().try_into().context(CONVERT_SHORTCUT_URL_ERROR)?;
        let icon = format!("{}-{}", ids.classid, i);

        if args.update_icons {
            store_icons(&icon, &name, &shortcut.icons, data, args.client.unwrap())
                .context("Failed to store shortcut icons")?;
        }

        let action = format!(
            "
[Desktop Action {actionid}]
Name={name}
Icon={icon}
Exec={exe} site launch {siteid} --url \"{url}\"
",
            actionid = i,
            siteid = ids.ulid,
            name = name,
            icon = icon,
            url = url,
            exe = exe,
        );

        entry += &action;
    }

    // Create the directory and write the file
    create_dir_all(directory).context(CREATE_APPLICATION_DIRECTORY_ERROR)?;
    write(filename, entry).context(WRITE_APPLICATION_FILE_ERROR)?;

    Ok(())
}

fn create_startup_entry(
    args: &IntegrationInstallArgs,
    ids: &SiteIds,
    data: &Path,
    config: &Path,
) -> Result<()> {
    let applications_entry = data.join("applications").join(format!("{}.desktop", ids.classid));
    let autostart_entry = config.join("autostart").join(format!("{}.desktop", ids.classid));

    if args.site.config.launch_on_login {
        // If launch on login is enabled, copy its shortcut to the autostart directory
        copy(applications_entry, autostart_entry).context(COPY_STARTUP_ENTRY_ERROR)?;
    } else {
        // Otherwise, try to remove its shortcut from the autostart directory
        let _ = remove_file(autostart_entry);
    }

    Ok(())
}

fn remove_desktop_entry(classid: &str, data: &Path) {
    let directory = data.join("applications");
    let filename = directory.join(format!("{classid}.desktop"));
    let _ = remove_file(filename);
}

fn remove_startup_entry(classid: &str, config: &Path) {
    let directory = config.join("autostart");
    let filename = directory.join(format!("{classid}.desktop"));
    let _ = remove_file(filename);
}

//////////////////////////////
// Interface
//////////////////////////////

#[inline]
pub fn install(args: &IntegrationInstallArgs) -> Result<()> {
    let ids = SiteIds::create_for(args.site);
    let exe = args.dirs.executables.join("firefoxpwa").display().to_string();

    let base = directories::BaseDirs::new().context(BASE_DIRECTORIES_ERROR)?;
    let data = base.data_dir().to_owned();
    let config = base.config_dir().to_owned();

    if args.update_icons {
        store_icons(&ids.classid, &ids.name, &args.site.icons(), &data, args.client.unwrap())
            .context("Failed to store web app icons")?;
    }

    create_desktop_entry(args, &ids, &exe, &data).context("Failed to create application entry")?;
    create_startup_entry(args, &ids, &data, &config).context("Failed to create startup entry")?;
    update_application_cache(&data);

    Ok(())
}

#[inline]
pub fn uninstall(args: &IntegrationUninstallArgs) -> Result<()> {
    let ids = SiteIds::create_for(args.site);

    let base = directories::BaseDirs::new().context(BASE_DIRECTORIES_ERROR)?;
    let data = &base.data_dir().to_owned();
    let config = &base.config_dir().to_owned();

    remove_icons(&ids.classid, data);
    remove_desktop_entry(&ids.classid, data);
    remove_startup_entry(&ids.classid, config);
    update_application_cache(data);

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs::{Permissions, set_permissions};
    use std::io::Cursor;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use image::{ImageBuffer, ImageFormat, Rgba};
    use tempfile::TempDir;
    use urlencoding::encode;
    use web_app_manifest::types::Url as ManifestUrl;

    use super::*;

    const OPAQUE: Rgba<u8> = Rgba([255, 0, 0, 255]);

    fn opaque_image(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(width, height, OPAQUE))
    }

    fn png_icon(width: u32, height: u32) -> IconResource {
        image_icon(&opaque_image(width, height))
    }

    fn image_icon(img: &DynamicImage) -> IconResource {
        let mut bytes = Vec::new();
        let mut cursor = Cursor::new(&mut bytes);
        img.write_to(&mut cursor, ImageFormat::Png).unwrap();
        data_icon(&format!("data:image/png,{}", urlencoding::encode_binary(&bytes)))
    }

    fn data_icon(url: &str) -> IconResource {
        IconResource {
            src: ManifestUrl::Absolute(url.parse().unwrap()),
            sizes: [ImageSize::Any].iter().cloned().collect(),
            purpose: [ImagePurpose::Any].iter().cloned().collect(),
            r#type: None,
            label: None,
        }
    }

    fn stored_icons(data: &Path) -> Vec<String> {
        let mut paths = Vec::new();
        for directory in read_dir(data.join("icons/hicolor")).unwrap() {
            for file in read_dir(directory.unwrap().path().join("apps")).unwrap() {
                let path = file.unwrap().path();
                paths.push(path.strip_prefix(data).unwrap().display().to_string());
            }
        }
        paths.sort();
        paths
    }

    #[test]
    fn fit_icon_uses_square_theme_sizes() {
        let cases = [
            ((16, 16), 16),
            ((48, 48), 48),
            ((512, 512), 512),
            ((10, 10), 16),
            ((100, 100), 96),
            ((1024, 1024), 512),
            ((236, 252), 192),
            ((252, 236), 192),
            ((256, 128), 256),
            ((1080, 1920), 512),
            ((1920, 1080), 512),
        ];

        for ((width, height), size) in cases {
            let fitted = fit_icon(opaque_image(width, height));
            assert_eq!(fitted.dimensions(), (size, size), "icon {width}x{height}");
        }
    }

    #[test]
    fn fit_icon_centers_non_square_icons() {
        // A 1080x1920 icon is scaled to 288x512 and centered horizontally
        let fitted = fit_icon(opaque_image(1080, 1920));
        assert_eq!(fitted.get_pixel(0, 256)[3], 0);
        assert_eq!(fitted.get_pixel(511, 256)[3], 0);
        assert_eq!(fitted.get_pixel(256, 0), OPAQUE);
        assert_eq!(fitted.get_pixel(256, 511), OPAQUE);
    }

    #[test]
    fn store_icons_prefers_exact_sizes() {
        let client = Client::new();
        let id = "FFPWA-TEST";

        // Fitted icons have a transparent corner, icons with the exact size are opaque
        let cases = [
            (png_icon(48, 48), png_icon(60, 50), 48),
            (png_icon(512, 512), png_icon(1080, 1920), 512),
        ];

        for (exact, fitted, size) in cases {
            for icons in [[exact.clone(), fitted.clone()], [fitted.clone(), exact.clone()]] {
                let data = TempDir::new().unwrap();
                store_icons(id, "Test", &icons, data.path(), &client).unwrap();

                let path = format!("icons/hicolor/{size}x{size}/apps/{id}.png");
                let img = image::open(data.path().join(path)).unwrap();
                assert_eq!(img.get_pixel(0, 0), OPAQUE, "{size}x{size} icon");
            }
        }
    }

    #[test]
    fn store_icons_keeps_exact_icons_unchanged() {
        let data = TempDir::new().unwrap();
        let client = Client::new();
        let id = "FFPWA-TEST";

        let pixel = Rgba([0x1234, 0x5678, 0x9abc, 0xffff]);
        let img = DynamicImage::ImageRgba16(ImageBuffer::from_pixel(48, 48, pixel));
        store_icons(id, "Test", &[image_icon(&img)], data.path(), &client).unwrap();

        let path = format!("icons/hicolor/48x48/apps/{id}.png");
        let stored = image::open(data.path().join(path)).unwrap();
        assert_eq!(stored.as_rgba16().map(|img| *img.get_pixel(0, 0)), Some(pixel));
    }

    #[test]
    fn store_icons_uses_literal_data_path() {
        let client = Client::new();
        let id = "FFPWA-TEST";

        // Data paths with glob characters and with bytes that are not valid UTF-8
        let cases = [
            (OsStr::new("data[1]"), OsStr::new("data1")),
            (OsStr::from_bytes(b"data\xff"), OsStr::new("data\u{fffd}")),
        ];

        for (name, other_name) in cases {
            let root = TempDir::new().unwrap();
            let data = root.path().join(name);

            // Icons in other directories must be kept
            let other = root.path().join(other_name).join("icons/hicolor/64x64/apps");
            create_dir_all(&other).unwrap();
            write(other.join(format!("{id}.png")), "").unwrap();

            // Old icons in the data path must still be removed
            let old = data.join("icons/hicolor/1080x1920/apps");
            create_dir_all(&old).unwrap();
            write(old.join(format!("{id}.png")), "").unwrap();

            // Files that are not stored icons must be kept
            let apps = data.join("icons/hicolor/48x48/apps");
            create_dir_all(&apps).unwrap();
            write(apps.join(format!("{id}.icon")), "").unwrap();

            store_icons(id, "Test", &[png_icon(48, 48)], &data, &client).unwrap();
            assert!(other.join(format!("{id}.png")).exists(), "{other_name:?}");
            let expected = [
                "icons/hicolor/48x48/apps/FFPWA-TEST.icon",
                "icons/hicolor/48x48/apps/FFPWA-TEST.png",
            ];
            assert_eq!(stored_icons(&data), expected, "{name:?}");
        }
    }

    #[test]
    fn store_icons_keeps_previous_icons_on_failure() {
        let data = TempDir::new().unwrap();
        let client = Client::new();
        let id = "FFPWA-TEST";

        store_icons(id, "Test", &[png_icon(512, 512)], data.path(), &client).unwrap();

        // Make storing the required 48x48 icon fail
        let required = data.path().join(format!("icons/hicolor/48x48/apps/{id}.png"));
        remove_file(&required).unwrap();
        create_dir_all(&required).unwrap();

        // A fitted 1080x1920 icon would replace the installed 512x512 icon
        let icons = [png_icon(1080, 1920)];
        assert!(store_icons(id, "Test", &icons, data.path(), &client).is_err());

        let path = data.path().join(format!("icons/hicolor/512x512/apps/{id}.png"));
        assert_eq!(image::open(path).unwrap().get_pixel(0, 0), OPAQUE);
    }

    #[test]
    fn store_icons_keeps_previous_icons_when_icons_fail() {
        let client = Client::new();
        let id = "FFPWA-TEST";
        let invalid = [data_icon("data:image/png,invalid")];

        // A new web app still gets the generated 48x48 icon
        let data = TempDir::new().unwrap();
        store_icons(id, "Test", &invalid, data.path(), &client).unwrap();
        assert_eq!(stored_icons(data.path()), ["icons/hicolor/48x48/apps/FFPWA-TEST.png"]);

        // Installed icons are kept when no new icon can be processed
        store_icons(id, "Test", &[png_icon(512, 512)], data.path(), &client).unwrap();
        let path = data.path().join(format!("icons/hicolor/512x512/apps/{id}.png"));
        let installed = std::fs::read(&path).unwrap();

        store_icons(id, "Test", &invalid, data.path(), &client).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), installed);
    }

    #[test]
    fn store_icons_replaces_icons_only_with_valid_svg_icons() {
        let client = Client::new();
        let id = "FFPWA-TEST";
        let svg_icon = |svg: &str| data_icon(&format!("data:image/svg+xml,{}", encode(svg)));

        let data = TempDir::new().unwrap();
        store_icons(id, "Test", &[png_icon(512, 512)], data.path(), &client).unwrap();
        let path = data.path().join(format!("icons/hicolor/512x512/apps/{id}.png"));
        let installed = std::fs::read(&path).unwrap();

        // Installed icons are kept when the new SVG icon cannot be parsed
        let invalid = [svg_icon("<svg")];
        store_icons(id, "Test", &invalid, data.path(), &client).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), installed);

        // Installed icons are replaced by a valid SVG icon
        let valid = [svg_icon(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#)];
        store_icons(id, "Test", &valid, data.path(), &client).unwrap();
        let expected = [
            "icons/hicolor/48x48/apps/FFPWA-TEST.png",
            "icons/hicolor/scalable/apps/FFPWA-TEST.svg",
        ];
        assert_eq!(stored_icons(data.path()), expected);
    }

    #[test]
    fn store_icons_does_not_follow_symbolic_links() {
        let root = TempDir::new().unwrap();
        let data = root.path().join("data");
        let hicolor = data.join("icons/hicolor");
        let client = Client::new();
        let id = "FFPWA-TEST";

        // An icon outside the icon theme, linked as the apps directory of another size
        let outside = root.path().join("outside");
        create_dir_all(&outside).unwrap();
        write(outside.join(format!("{id}.png")), "").unwrap();
        create_dir_all(hicolor.join("64x64")).unwrap();
        symlink(&outside, hicolor.join("64x64/apps")).unwrap();

        // A size directory linked to the directory of a current icon
        symlink(hicolor.join("48x48"), hicolor.join("48")).unwrap();

        store_icons(id, "Test", &[png_icon(48, 48)], &data, &client).unwrap();
        assert!(outside.join(format!("{id}.png")).exists());
        assert!(hicolor.join(format!("48x48/apps/{id}.png")).exists());
    }

    #[test]
    fn store_icons_does_not_create_files_next_to_required_icon() {
        let data = TempDir::new().unwrap();
        let client = Client::new();
        let id = "FFPWA-TEST";

        store_icons(id, "Test", &[png_icon(512, 512)], data.path(), &client).unwrap();

        // The generated 48x48 icon must be stored to an existing file in a read-only directory
        let apps = data.path().join("icons/hicolor/48x48/apps");
        set_permissions(&apps, Permissions::from_mode(0o555)).unwrap();

        let result = store_icons(id, "Test", &[png_icon(256, 256)], data.path(), &client);
        set_permissions(&apps, Permissions::from_mode(0o755)).unwrap();
        result.unwrap();
    }

    #[test]
    fn store_icons_does_not_read_required_icon() {
        let data = TempDir::new().unwrap();
        let client = Client::new();
        let id = "FFPWA-TEST";

        store_icons(id, "Test", &[png_icon(512, 512)], data.path(), &client).unwrap();

        // The generated 48x48 icon must be stored to a write-only file
        let required = data.path().join(format!("icons/hicolor/48x48/apps/{id}.png"));
        set_permissions(&required, Permissions::from_mode(0o200)).unwrap();

        store_icons(id, "Test", &[png_icon(256, 256)], data.path(), &client).unwrap();
    }

    #[test]
    fn store_icons_replaces_previous_icons() {
        let data = TempDir::new().unwrap();
        let client = Client::new();
        let id = "FFPWA-TEST";

        // Icons of other web apps and of shortcuts must be kept
        for other in ["FFPWA-OTHER", "FFPWA-TEST-0"] {
            store_icons(other, "Other", &[png_icon(64, 64)], data.path(), &client).unwrap();
        }

        // Previously stored SVG icons must be removed as well
        let svgs = [("scalable", "FFPWA-TEST.svg"), ("symbolic", "FFPWA-TEST-symbolic.svg")];
        for (directory, name) in svgs {
            let directory = data.path().join(format!("icons/hicolor/{directory}/apps"));
            create_dir_all(&directory).unwrap();
            write(directory.join(name), "<svg/>").unwrap();
        }

        store_icons(id, "Test", &[png_icon(1080, 1920)], data.path(), &client).unwrap();
        let expected = [
            "icons/hicolor/48x48/apps/FFPWA-OTHER.png",
            "icons/hicolor/48x48/apps/FFPWA-TEST-0.png",
            "icons/hicolor/48x48/apps/FFPWA-TEST.png",
            "icons/hicolor/512x512/apps/FFPWA-TEST.png",
            "icons/hicolor/64x64/apps/FFPWA-OTHER.png",
            "icons/hicolor/64x64/apps/FFPWA-TEST-0.png",
        ];
        assert_eq!(stored_icons(data.path()), expected);
        for size in [48, 512] {
            let path = format!("icons/hicolor/{size}x{size}/apps/{id}.png");
            let img = image::open(data.path().join(path)).unwrap();
            assert_eq!(img.dimensions(), (size, size));
        }

        store_icons(id, "Test", &[png_icon(256, 256)], data.path(), &client).unwrap();
        let expected = [
            "icons/hicolor/256x256/apps/FFPWA-TEST.png",
            "icons/hicolor/48x48/apps/FFPWA-OTHER.png",
            "icons/hicolor/48x48/apps/FFPWA-TEST-0.png",
            "icons/hicolor/48x48/apps/FFPWA-TEST.png",
            "icons/hicolor/64x64/apps/FFPWA-OTHER.png",
            "icons/hicolor/64x64/apps/FFPWA-TEST-0.png",
        ];
        assert_eq!(stored_icons(data.path()), expected);
    }
}
