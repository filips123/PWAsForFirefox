import { XPCOMUtils } from 'resource://gre/modules/XPCOMUtils.sys.mjs';

const lazy = {};

ChromeUtils.defineESModuleGetters(lazy, {
  AppConstants: 'resource://gre/modules/AppConstants.sys.mjs',
  NetUtil: 'resource://gre/modules/NetUtil.sys.mjs',
  sanitizeString: 'resource://pwa/utils/common.sys.mjs',
  xPref: 'resource://pwa/utils/xPref.sys.mjs',
});

XPCOMUtils.defineLazyServiceGetter(lazy, 'ImgTools', '@mozilla.org/image/tools;1', Ci.imgITools);
XPCOMUtils.defineLazyServiceGetter(lazy, 'WinTaskbar', '@mozilla.org/windows-taskbar;1', Ci.nsIWinTaskbar);
XPCOMUtils.defineLazyServiceGetter(lazy, 'WinUIUtils', '@mozilla.org/windows-ui-utils;1', Ci.nsIWindowsUIUtils);

function hexToRgb (hex) {
  // We need to remove alpha/transparency channel because windows cannot be transparent
  // Colors will always be in #rrggbb or #rrggbbaa because they are processed by a Rust library
  return hex.substring(0, 7).match(/^#?([a-f\d]{2})([a-f\d]{2})([a-f\d]{2})$/i).slice(1).map(c => parseInt(c, 16));
}

function configureThemeColor (window, colorR, colorG, colorB) {
  // Calculate relative luminance using the WCAG sRGB formula
  // https://www.w3.org/TR/WCAG22/#dfn-relative-luminance
  const linearize = (value) => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  };
  const luminance =
    0.2126 * linearize(colorR) +
    0.7152 * linearize(colorG) +
    0.0722 * linearize(colorB);

  const backgroundColor = `rgb(${colorR}, ${colorG}, ${colorB})`;
  const textColor = luminance > 0.179 ? 'black' : 'white';
  const colorScheme = luminance > 0.179 ? 'light' : 'dark';

  const root = window.document.documentElement;
  root.style.setProperty('--firefoxpwa-theme-background-color', backgroundColor);
  root.style.setProperty('--firefoxpwa-theme-text-color', textColor);
  root.style.setProperty('--firefoxpwa-theme-color-scheme', colorScheme);
}

function configureBackgroundColor(window, colorR, colorG, colorB) {
  const root = window.document.documentElement;
  root.style.setProperty('--firefoxpwa-browser-background-color', `rgb(${colorR}, ${colorG}, ${colorB})`);
}

function loadImage (uri) {
  return new Promise((resolve, reject) => {
    let channel = lazy.NetUtil.newChannel({
      uri: uri,
      loadUsingSystemPrincipal: true,
    });

    lazy.ImgTools.decodeImageFromChannelAsync(
      uri,
      channel,
      (container, status) => {
        if (Components.isSuccessCode(status)) {
          resolve({
            type: channel.contentType,
            container,
          });
        } else {
          reject(Components.Exception('Failed to load image', status));
        }
      },
      null
    );
  });
}

export function buildIconList (icons, purpose = 'any') {
  let iconList = [];

  for (let icon of icons) {
    if (!icon.purpose.split(' ').includes(purpose)) continue;

    for (let sizeSpec of icon.sizes.split(' ')) {
      const size = sizeSpec === 'any' ? Number.MAX_SAFE_INTEGER : parseInt(sizeSpec);
      iconList.push({ icon, size });
    }
  }

  iconList.sort((a, b) => (a.size > b.size) ? 1 : -1);
  return iconList;
}

async function getIcon (icons, size) {
  // Filter out SVG icons as they are not supported by `setWindowIcon`
  // Support for SVG icons will be added in the future
  icons = icons.filter(icon => icon.icon.type !== 'image/svg+xml' && !icon.icon.src.endsWith('.svg'))

  if (icons.length === 0) return null;

  let icon = icons.find(icon => icon.size >= size);
  if (!icon) icon = icons[icons.length - 1];

  try {
    let image = await loadImage(Services.io.newURI(icon.icon.src));
    return image.container;
  } catch (error) {
    console.error(error);
    return null;
  }
}

async function setWindowIcons (window, site) {
  let iconList = buildIconList(site.config.icon_url ? [{
    purpose: 'any',
    sizes: 'any',
    src: site.config.icon_url,
  }] : site.manifest.icons);

  let windowIcons = await Promise.all([
    getIcon(iconList, lazy.WinUIUtils.systemSmallIconSize),
    getIcon(iconList, lazy.WinUIUtils.systemLargeIconSize),
  ]);

  if (windowIcons[0] || windowIcons[1]) {
    // There is a small delay here because otherwise `setWindowIcon` may fail
    // It shouldn't visually matter because the icon will be set by a shortcut anyway
    window.setTimeout(() => {
      lazy.WinUIUtils.setWindowIcon(window, windowIcons[0], windowIcons[1]);
    }, 100);
  }
}

function setWindowColors (window, site) {
  // Set the titlebar background and text colors
  if (site.manifest.background_color) {
    const color = hexToRgb(site.manifest.theme_color);
    configureThemeColor(window, color[0], color[1], color[2]);
  }

  // Set the window background color
  if (site.manifest.background_color) {
    const color = hexToRgb(site.manifest.background_color);
    configureBackgroundColor(window, color[0], color[1], color[2]);
  }
}

/**
 * Apply system integration to the provided window for the provided PWA site.
 *
 * On Windows, this function sets the AppUserModelID (GroupID) property of the
 * window, allowing grouping multiple windows of the same site in the Windows
 * taskbar and preventing grouping different sites. It also sets taskbar windows
 * icons to prevent incorrect behavior when pinning/unpinning the shortcut.
 *
 * On all systems it sets the window name, the window `icon` attribute to prevent
 * problems on some desktop environments (for example, Xfce), `windowclass` and
 * `windowname` attributes to prevent grouping different web apps, and window
 * colors based on the colors from the manifest.
 *
 * @param {ChromeWindow&Window} window - Window where integration should be applied
 * @param {object} site - Site config for which integration should be used
 */
export function applySystemIntegration (window, site) {
  // Set title only on the main browser chrome window
  if (window.location.href === lazy.AppConstants.BROWSER_CHROME_URL) {
    const name = lazy.sanitizeString(site.config.name || site.manifest.name || site.manifest.short_name);
    window.document.title = name || new URL(site.manifest.scope).host;
  }

  window.document.documentElement.setAttribute('icon', `FFPWA-${site.ulid}`);
  window.document.documentElement.setAttribute('windowclass', `FFPWA-${site.ulid}`);
  window.document.documentElement.setAttribute('windowname', `FFPWA-${site.ulid}`);

  if (lazy.AppConstants.platform === 'win') {
    lazy.WinTaskbar.setGroupIdForWindow(window, `filips.firefoxpwa.${site.ulid}`);
    setWindowIcons(window, site);
  }

  // This needs some timeout so it can read preferences
  window.setTimeout(() => {
    if (!window.document.head) return;
    setWindowColors(window, site);
  }, 0);
}

/**
 * Apply dynamic theme color from the content's meta tag.
 *
 * If the color is not specified, it will be reverted to the color from the manifest.
 *
 * @param {ChromeWindow&Window} window - Window where integration should be applied
 * @param {{r: Number, g: Number, b: Number, a: Number} | null} color - Color that should be applied
 */
export function applyDynamicThemeColor (window, color) {
  if (color) {
    // Set the dynamic theme color from the meta tag
    configureThemeColor(window, color.r, color.g, color.b);
  } else if (window.gFFPWASiteConfig?.manifest.theme_color) {
    // Revert to the theme color from the manifest
    const color = hexToRgb(window.gFFPWASiteConfig.manifest.theme_color);
    configureThemeColor(window, color[0], color[1], color[2]);
  }
}
