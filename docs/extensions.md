# Extensions in Lemon (WebView2 runtime 159)

Lemon runs extensions in the WebView2 engine (`AreBrowserExtensionsEnabled`,
`ICoreWebView2Profile7::AddBrowserExtension`). WebView2 loads only unpacked
folders and has no browser UI for them: no toolbar, popup host, side panel,
extension menu, shortcut manager or Web Store download (Microsoft:
"extensions that include UI interactions (icon, badge, pop up…) can be loaded
and used but will have missing UI entry points";
github.com/MicrosoftEdge/WebView2Feedback/issues/5805: extension pages can only
run in a tab context). Lemon adds what it can from the host side.

| Area | Status | How |
|---|---|---|
| Install from the Chrome Web Store ("Add to Chrome") | shimmed | `webstore.js` replaces `chrome.webstorePrivate` / `chrome.management` on the store page; Lemon downloads the CRX from Google's update service through its proxy bridge (0.4.10) |
| CRX3 signature check | works (0.4.11) | every RSA-SHA256 and ECDSA-P256-SHA256 proof is verified over `"CRX3 SignedData\0" + len + signed_header_data + zip` (as `crx_verifier.cc`); the developer key must hash to the signed id; store downloads and updates must also carry the Web Store publisher key (SHA-256 `61f7f2a6…3667cf`) |
| Store id kept | works | the CRX public key is written into `manifest.json` ("key") |
| Enable / disable / remove | works | `ICoreWebView2BrowserExtension::Enable` / `Remove`; state re-applied at start |
| Toolbar popup (`action.default_popup`) | shimmed | Lemon's own small view under the button; sizes itself (≤ 800×600); closes on Esc, a click outside, `window.close()`, a second click on its button. 0.4.11 fix: the popup's own messages no longer go through the chrome handler (which closed it at once) |
| `chrome.tabs.query({active:true, currentWindow/lastFocusedWindow})` from the popup | shimmed | WebView2 runs the popup as a tab, so the engine would answer with the popup itself; Lemon's popup script answers with the page tab you were on (matched by address). `chrome.tabs.getCurrent()` → `undefined`, as in Chrome's popup |
| Other `chrome.tabs` / `chrome.windows` calls | engine | every Lemon page is a tab for the engine; ids, `sendMessage`, `executeScript` work as the engine does them; what `tabs.create` / `windows.create` do in WebView2 is untested |
| Pin / unpin on the toolbar | shimmed | `settings.ext_unpinned`; right-click a button or use the Extensions panel; at most 6 buttons |
| Keyboard shortcut to open the popup (`_execute_action`) | shimmed | Settings › Keyboard shortcuts lists each extension; default = the manifest's suggested key unless Lemon uses it (Bitwarden: Ctrl+Shift+Y) |
| Other extension commands (`chrome.commands.onCommand`) | not possible | a host cannot fire the event; WebView2 has no extension keybinding registry |
| Options page | shimmed | opened in a tab (`chrome-extension://<id>/<options>`) |
| Side panel (`chrome.sidePanel`) | partly | the side panel page can be opened in a tab (toolbar button menu); a real side-panel context is not possible (WebView2Feedback #5805) |
| Updates | shimmed (0.4.11) | once a day (and "Check for updates"): `clients2.google.com/service/update2/crx?response=updatecheck` through the proxy; a newer version is downloaded, its SHA-256 compared with the answer's `hash_sha256`, CRX3 + store signatures checked, unpacked into a new folder and added with the same id |
| Badge text / icon changes (`action.setBadgeText`, `setIcon`) | not possible | WebView2 exposes no badge to the host; reading it would need a resident extension page per extension |
| `action.onClicked` (extensions without a popup) | not possible | the event cannot be fired from outside the extension |
| Context menu entries (`chrome.contextMenus`) | engine | Lemon keeps the engine's page menu and only adds its own items; whether WebView2 shows extension entries there is the engine's (reported to work in WebView2Feedback #3728) |
| Per-site access ("on click / on specific sites") | not possible | no runtime host-permission API in WebView2; changing `manifest.json` would remove the extension |
| Incognito | n/a | Lemon has no incognito window |
| `offscreen`, `storage`, `alarms`, `scripting`, `declarativeNetRequest`, content scripts, service worker | engine | run inside the engine as in Edge |
| `identity` (launchWebAuthFlow / getAuthToken) | likely not | needs browser sign-in UI |
| `nativeMessaging` (desktop apps, Windows Hello unlock) | likely not | the engine has no native host registration for Lemon |
| Manifest V2 | refused by the engine in most cases | MV2 is gone from Chromium 13x+ |
