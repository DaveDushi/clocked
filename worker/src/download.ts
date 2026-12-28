// Installer / extension download redirects. Assets live on the GitHub "latest
// release" and use stable filenames so these URLs never need a version bump.
export const DOWNLOAD_URL_WIN =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-setup.exe";
export const DOWNLOAD_URL_MAC =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-setup.dmg";
export const DOWNLOAD_URL_LINUX =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-linux-x86_64-ubuntu-24.04.tar.gz";
/** Chrome/Edge extension zip (load unpacked after unzip). */
export const DOWNLOAD_URL_EXTENSION =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-chrome.zip";

// Back-compat: existing callers/links import DOWNLOAD_URL for the Windows installer.
export const DOWNLOAD_URL = DOWNLOAD_URL_WIN;

export function isDownloadMethod(method: string): boolean {
  return method === "GET" || method === "HEAD";
}

function redirect(location: string): Response {
  return new Response(null, {
    status: 302,
    headers: { location, "cache-control": "no-store" },
  });
}

/** True for macOS desktop browsers (excludes iPhone/iPad, which can't run the app). */
function isMac(userAgent: string | null): boolean {
  const ua = userAgent ?? "";
  return /Mac OS X|Macintosh/i.test(ua) && !/iPhone|iPad|iPod/i.test(ua);
}

/** Desktop Linux only; Android also reports Linux and cannot run the app. */
function isLinux(userAgent: string | null): boolean {
  return /Linux|X11/i.test(userAgent ?? "") && !/Android/i.test(userAgent ?? "");
}

/** Phones, tablets and Chromebooks cannot run the desktop app. */
function isUnsupported(userAgent: string | null): boolean {
  return /iPhone|iPad|iPod|Android|CrOS/i.test(userAgent ?? "");
}

/** `/download` picks the installer for the visitor's OS, and the Windows one when it is unknown. */
export function downloadResponse(userAgent: string | null): Response {
  if (isUnsupported(userAgent)) return redirect("/#access");
  return redirect(isMac(userAgent) ? DOWNLOAD_URL_MAC : isLinux(userAgent) ? DOWNLOAD_URL_LINUX : DOWNLOAD_URL_WIN);
}

/** `/download/mac` — always the macOS disk image. */
export function downloadMacResponse(): Response {
  return redirect(DOWNLOAD_URL_MAC);
}

/** `/download/linux` — always the Linux tarball. */
export function downloadLinuxResponse(): Response {
  return redirect(DOWNLOAD_URL_LINUX);
}

/** `/download/win` — always the Windows installer. */
export function downloadWinResponse(): Response {
  return redirect(DOWNLOAD_URL_WIN);
}

/** `/download/extension` (and `/download/chrome`) — Chrome/Edge extension zip. */
export function downloadExtensionResponse(): Response {
  return redirect(DOWNLOAD_URL_EXTENSION);
}
