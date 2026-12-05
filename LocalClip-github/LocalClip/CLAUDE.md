# LocalClip — project notes

Native Windows clipboard-history manager. Full plan: [PLAN.md](PLAN.md). Original spec: [docs/spec.md](docs/spec.md).

## Scope decisions (from the user)
- OUT: screen capture, screen recording, OCR, translation, sync. Encryption deferred.
- User communicates in Hebrew; reply in Hebrew, gender-neutral phrasing for the user. UI is Hebrew (RTL) with English option.
- Top priority: invisible performance (event-driven, near-zero idle CPU, low RAM). No network code at all.
- At the end: install to %LOCALAPPDATA%\Programs\LocalClip, zip source, and remove dev tools only after user approval.

## Stack
- Rust stable MSVC, `windows` crate (Win32 + Direct2D/DirectWrite + WIC), `rusqlite` bundled (FTS5 trigram), `xxhash-rust`, `embed-resource`.
- Code lives in `localclip/`; test/measure scripts in `scripts/`; final exe in `dist/`.

## Key technical rules
- Capture via AddClipboardFormatListener; never poll, never keyboard-hook. Read clipboard on a worker thread with retry; never block UI thread.
- Skip items carrying ExcludeClipboardContentFromMonitorProcessing / Clipboard Viewer Ignore / CanIncludeInClipboardHistory=0. Ignore own writes via clipboard sequence number.
- Prefer text over image when both exist (avoid forcing Office delayed rendering).
- Paste: restore previous foreground window, wait for modifiers released, SendInput Ctrl+V. Files re-pasted as DROPEFFECT_COPY.
- Never log clip content. Never touch Win+V.
- Number-key paste default is Ctrl+1–9 (plain 1–9 optional) — deliberate deviation from spec.
