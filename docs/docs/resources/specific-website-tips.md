# Specific Website Tips

## Websites With Multiple Domains

Some websites use multiple domains, for example for Single Sign-on (SSO). This is normally
not a problem, but if you have enabled [the "Open out-of-scope URLs in a default browser"
option](../user-guide/browser.md#open-out-of-scope-urls-in-the-default-browser), those
functionalities may not work properly (for example, you may not be able to log in), as
any out-of-scope domains will be redirected to the default browser. For those websites,
you will have to additionally use [the "Domains always allowed to be opened in the app
browser" option](../user-guide/browser.md#domains-always-allowed-to-be-opened-in-the-app-browser)
to set domains that should always be opened in the app browser.

We maintain a list of recommended values for some popular websites and services where this
is needed. If you know another popular website that is not already listed, or would like
to change something in this list, please create a new issue or PR.

| Website                | Domains                                    |
|------------------------|--------------------------------------------|
| Apple                  | `appleid.apple.com`                        |
| Facebook, Instagram    | `www.facebook.com`                         |
| Google, Gmail, YouTube | `accounts.google.com`                      |
| Microsoft, Outlook     | `login.live.com,login.microsoftonline.com` |
| Proton                 | `account.proton.me`                        |
| Spotify                | `accounts.spotify.com`                     |
| Notion                 | `www.notion.com`                           |

## Websites With Invalid Manifests

Some websites cannot be installed with the manifest enabled because their manifests are
invalid or do not follow the specifications properly. To install such websites, you can
try disabling the use of manifest for determining the app properties.

We maintain a list of known websites with those problems. If you have a problem installing
another website that is not on this list, please create a new issue or PR. If you believe
that a website on this list follows the specifications, but cannot be installed because
of a bug in PWAsForFirefox, please create a new issue.

| Website                                    | Details                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | Issue                                                                                                                        |
|--------------------------------------------|----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|------------------------------------------------------------------------------------------------------------------------------|
| [Old Reddit](https://old.reddit.com/)      | Reddit's manifest contains `shortcuts` items that use relative URLs. According [to the manifest specification](https://w3c.github.io/manifest/#processing-shortcut-items), shortcut URLs should be parsed with the manifest URL as the base URL, and the resulting URL should be within the scope (which is determined based on the document URL). Because the manifest is located on a different domain than the main website, shortcuts will be parsed with the wrong URL as a base and fail the required checks. As a workaround, install Reddit without the manifest enabled or use the new Reddit design. | [#61](https://github.com/filips123/PWAsForFirefox/issues/61), [#485](https://github.com/filips123/PWAsForFirefox/issues/485) |
| [Google Tasks](https://tasks.google.com/)  | Google Tasks' manifest is restricted behind login, so the native program cannot access it. As a workaround, install Google Tasks without the manifest enabled.                                                                                                                                                                                                                                                                                                                                                                                                                                                 | [#714](https://github.com/filips123/PWAsForFirefox/issues/714)                                                               |
| [Twitter/X](https://x.com/)                | Twitter's manifest contains `screenshots` and `shortcuts` items that do not provide image URLs. As a workaround, install Twitter without the manifest enabled.                                                                                                                                                                                                                                                                                                                                                                                                                                                 | [#724](https://github.com/filips123/PWAsForFirefox/issues/724)                                                               |
| [Z.AI](https://chat.z.ai/)                 | Z.AI's manifest is served on a different domain and specifies a start URL relative to the manifest URL. As a result, the start URL is resolved to a different domain than the main document, which fails the required checks. As a workaround, install Z.AI without the manifest enabled.                                                                                                                                                                                                                                                                                                                      | [#792](https://github.com/filips123/PWAsForFirefox/issues/792)                                                               |
| [Microsoft Teams](https://teams.live.com/) | Microsoft Teams's manifest specifies the scope as `/v2/`, while the protocol handler URL is set to outside the scope. Because of this, the manifest fails the required checks. As a workaround, install Microsoft Teams without the manifest enabled.                                                                                                                                                                                                                                                                                                                                                          | [#815](https://github.com/filips123/PWAsForFirefox/issues/815)                                                               |
