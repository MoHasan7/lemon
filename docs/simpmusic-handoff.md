# SimpMusic sign-in handoff (SMLH1) — "Sign in for SimpMusic"

Lemon side: `src/simpsign.rs` (window, cookie reading, sealing, posting; tests `cargo test simpsign`). SimpMusic side: `LemonHandoff.kt` / `LemonHandoffReceiver.kt` in MoHasan7/SimpMusic.

SimpMusic Fix for Windows can take its YouTube Music sign-in from **Lemon**
(github.com/MoHasan7/lemon, 0.4.12+). Lemon signs in to Google in a private, temporary WebView2
profile through its own proxy, then hands the cookies to SimpMusic on the same computer. Nothing
comes from the phone and nothing goes over the network: the handoff is one HTTP request to
`127.0.0.1`.

The same document is kept in both repositories (SimpMusic: `docs/lemon-handoff.md`, Lemon:
`docs/simpmusic-handoff.md`), and both check the same test vectors in CI
(SimpMusic `docs/lemon-handoff-vectors.json` = Lemon `docs/simpmusic-handoff-vectors.json`; SimpMusic `fix/ci/LemonHandoffCheck.kt`, Lemon
`cargo test simpsign`). Reference implementation and vector generator:
SimpMusic `fix/ci/lemon_handoff_vectors.py`, Lemon `tools/simpmusic_handoff_vectors.py` (identical).

## Flow

1. SimpMusic (Log in › **Sign in with Lemon**) opens a one-time HTTP listener on `127.0.0.1`, on a
   port the OS picks, and makes a fresh 20-byte random **code**.
2. It starts Lemon: `lemon.exe --simpmusic-signin <port> <code>`. lemon.exe is found from the
   `lemon://` protocol registration (`HKCU\Software\Classes\lemon\shell\open\command`, written by
   Lemon's installer and by Lemon itself at start), `%LOCALAPPDATA%\Programs\Lemon\lemon.exe`, or a
   path picked with "Find lemon.exe…". Without Lemon the card shows the pairing text
   `SMLH1:<port>:<code>` to paste into Lemon › Settings › SimpMusic › **Sign in for SimpMusic**.
   Lemon also accepts `lemon://simpmusic-signin?port=<port>&code=<code>`.
3. Lemon calls `GET /smlh1/hello?n=<nonce>` and checks the proof, so it knows the listener has the
   code before the user signs in (a wrong or expired code is reported at once).
4. Lemon shows its window: a Persian/English consent bar (what is sent, to whom, that it stays on
   this computer) above a private WebView2 page on Google's sign-in for YouTube Music. Its user data
   folder is new and temporary, its proxy is Lemon's proxy bridge, and device-bound session
   credentials are switched off (same switches as SimpMusic's private window).
5. The user presses **Send to SimpMusic** (enabled once YouTube's SAPISID cookie exists). Lemon reads
   the cookies with `ICoreWebView2CookieManager` for `youtube.com`, `music.youtube.com`,
   `accounts.google.com`, `google.com`, keeps only youtube.com/google.com domains, encrypts them and
   posts once to `http://127.0.0.1:<port>/smlh1/handoff`, checks the ack, closes the window and
   deletes the temporary profile.
6. SimpMusic decrypts, checks, answers with the ack, closes the listener, wipes code and keys, and
   saves the sign-in like any other (DPAPI-encrypted for the Windows user, core patches 09/10).

## Crypto

| item | value |
|---|---|
| code | 20 random bytes; shown as 32 RFC 4648 base32 letters in groups of 4 (`ABCD-EFGH-…`); parsing ignores dashes, spaces and case |
| keys | HKDF-SHA256(salt = `SMLH1 SimpMusic<-Lemon handoff`, ikm = code, info = `SMLH1 keys\|127.0.0.1:<port>`, L = 64) → AES-256-GCM key (first 32) ‖ HMAC-SHA256 key (last 32) |
| hello | `GET /smlh1/hello?n=<b64url 16 random bytes>` → `{"v":1,"app":"SimpMusic Fix","proof":b64url(HMAC(mac, "SMLH1 hello\|" + n))}` |
| handoff | `POST /smlh1/handoff`, `Content-Type: application/json`, body `{"v":1,"n":b64url(12-byte nonce),"ct":b64url(AES-GCM ciphertext ‖ 16-byte tag)}`, AAD = `SMLH1 handoff\|127.0.0.1:<port>` |
| ack | `{"ok":true,"ack":b64url(HMAC(mac, "SMLH1 ack\|" + n))}` where n is the request's nonce text |
| payload | UTF-8 JSON `{"v":1,"from":"Lemon","ts":<unix seconds>,"cookies":[{"name","value","domain","path","secure","httpOnly","expires"}]}` (`expires` −1 = session cookie) |

b64url = base64url without padding. The port is part of the key and the AAD, so a payload made for
one listener can't be replayed to another.

## Checks on the receiving side

* listens on the loopback address only; requests must come from loopback, carry `Host:
  127.0.0.1:<port>` or `localhost:<port>` (DNS rebinding) and **no** `Origin` header (a web page);
  POST must be `application/json`, body ≤ 512 KiB;
* the payload must decrypt (wrong code / tampering / other port fail), be `v:1`, have `ts` within
  5 minutes of SimpMusic's clock, and hold a YouTube sign-in (`SAPISID` or `__Secure-3PAPISID` on a
  youtube.com domain); cookies outside youtube.com/google.com (and values with `;` or line breaks)
  are dropped;
* single use: the first valid payload closes the listener; 5 refused requests close it too;
* expiry: 5 minutes for Lemon's hello, then 10 more minutes for the user to sign in to Google;
* logs never contain the code, keys, port, cookie names/values or file paths (Lemon's standing rule:
  hosts only).

## Threat model and limits

* Protects against: other machines (loopback only), web pages in any browser (Origin/Host checks,
  JSON POST, no CORS), a stale or replayed payload (one-time code, port-bound key, time window,
  single use), a tampered payload (AEAD), credentials leaking into logs.
* Does **not** protect against malware already running as the same Windows user: it can read the
  command line (`--simpmusic-signin <port> <code>`), the clipboard, or the DPAPI-protected sign-in
  itself. That is the same boundary as every other sign-in on that account.
* A `lemon://simpmusic-signin` link opened from a web page only opens Lemon's consent window; it
  can't send anything without the user signing in and pressing Send, and only to 127.0.0.1.
* The sign-in becomes a Google session of Lemon's WebView2 ("Edge on Windows" in Google Account ›
  Security › Your devices); signing it out there signs SimpMusic out too.
