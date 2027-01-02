# Browser automation

The `browser` tool drives a headless Chromium/Chrome browser over the Chrome
DevTools Protocol (CDP) for web app testing and screenshots. A session starts
on the first action and stays alive across tool calls until `close`.

## Starting a browser

With no `connect` parameter, the tool launches a headless browser with an
isolated temporary profile:

```
--headless=new --disable-gpu --no-first-run --no-default-browser-check
--disable-dev-shm-usage --no-sandbox --remote-debugging-port=0
--user-data-dir=<temp profile> about:blank
```

It looks for `TIPPLETREE_BROWSER` first, then tries `chromium`,
`chromium-browser`, `google-chrome`, `google-chrome-stable`, `chrome`,
`microsoft-edge`, and `brave-browser`. The browser must be installed locally;
if none is found the tool reports which attempts failed.

To drive an already running browser, pass `connect` with a DevTools page
WebSocket URL (`ws://host:port/devtools/page/...`) or an HTTP endpoint such as
`http://127.0.0.1:9222`; the tool reads `/json/list` for a page target (or
creates one) and attaches to it.

## Actions

| Action | Parameters | Result |
| --- | --- | --- |
| `navigate` | `url` | navigates, waits for the new document to take over and reach `document.readyState === "complete"`, returns the final URL and title |
| `click` | `selector` | rejects hidden (`display: none`, `visibility: hidden`, zero-size box) and disabled elements, scrolls the element into view, and clicks it |
| `type` | `selector`, `text` | focuses the element and fills it according to its kind: an `<input>` or `<textarea>` through the native value setter, a `<select>` by option value or label, or a `contenteditable` element through its text; fires `input` and `change` events and errors on other elements |
| `evaluate` | `script` | evaluates a JavaScript expression with `awaitPromise`, returning the value as text or pretty JSON |
| `text` | optional `selector` | returns `innerText` of the element, or of `document.body` |
| `wait_for` | `selector` | polls until the selector matches, retrying through navigation context swaps, then reports `found` |
| `screenshot` | optional `path`, `full_page` | captures a PNG (default `screenshot.png`), saves it, and attaches it as an image result; `full_page` reads `Page.getLayoutMetrics` and clips to the CSS content size beyond the viewport |
| `viewport` | `width`, `height` | sets the device metrics override (1 to 10000) |
| `status` | none | current `location.href` and `document.title` |
| `close` | none | shuts down the browser process and removes its temporary profile |

`timeout_ms` bounds navigation and `wait_for` waits and sets the deadline for
each DevTools reply (default 15000, maximum 120000). Navigation only accepts
`http://`, `https://`, and `about:blank`;
`javascript:` and `file:` URLs are rejected. Screenshot paths go through the
sandbox write check and parent directories are created. Tool output is capped
at 20000 characters; the screenshot image is attached when it fits the 5 MiB
image limit.

## Examples

```json
{"action": "navigate", "url": "http://127.0.0.1:3000"}
{"action": "viewport", "width": 1280, "height": 800}
{"action": "type", "selector": "#email", "text": "ada@example.com"}
{"action": "click", "selector": "button[type=submit]"}
{"action": "wait_for", "selector": ".dashboard"}
{"action": "text", "selector": "main"}
{"action": "screenshot", "path": "artifacts/dashboard.png", "full_page": true}
{"action": "close"}
```

## Comparing screenshots

`screenshot_compare` compares two PNG screenshots pixel by pixel. It takes
`baseline` and `current` paths, an optional `threshold` fraction from 0 to 1
(default 0.01) of differing pixels that is still considered a match, and an
optional `diff_path` where a diff PNG is written with differing pixels in red.
It succeeds when the differing fraction is at or below the threshold and
returns an error when the images differ beyond it or have different sizes.
Supported inputs are non-interlaced 8-bit grayscale, RGB, grayscale-alpha, and
RGBA PNGs up to the image size limit.

```json
{"baseline": "artifacts/baseline.png", "current": "artifacts/dashboard.png", "threshold": 0.005, "diff_path": "artifacts/diff.png"}
```

## Protocol notes

The tool speaks CDP over a minimal built-in WebSocket client: it performs the
HTTP upgrade handshake, masks client frames, reassembles fragmented messages,
answers ping frames, rejects frames over 64 MiB, and rejects a reassembled
message past 64 MiB. The TCP connect and the upgrade handshake each stop after
five seconds, so an endpoint that accepts the socket and never answers fails
with `browser handshake timed out` instead of hanging. Each command waits for
the matching `id` reply within `timeout_ms` and ignores asynchronous protocol
events. Errors from the
browser (missing elements, script exceptions, failed commands) come back as
tool errors without killing the session.
