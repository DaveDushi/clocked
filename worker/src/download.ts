// Installer download redirects. Assets live on the GitHub "latest
// release" and use stable filenames so these URLs never need a version bump.
export const DOWNLOAD_URL_WIN =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-setup.exe";
export const DOWNLOAD_URL_MAC =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-setup.dmg";
export const DOWNLOAD_URL_LINUX =
  "https://github.com/DaveDushi/clocked/releases/latest/download/clocked-linux-x86_64-ubuntu-24.04.tar.gz";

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

export function downloadExtensionResponse(): Response {
  return new Response('<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Clocked extension retired</title><main style="max-width:36rem;margin:12vh auto;padding:1rem;font:18px/1.6 system-ui"><h1>The Clocked Chrome extension is retired</h1><p>If you installed it, uninstall it from your browser. In Clocked Settings, revoke its device token and generate a replacement for any device that shared it.</p><p>The current desktop release does not read app names, window titles, or websites.</p><a href="/dashboard">Open dashboard</a></main>', { headers: { "content-type": "text/html; charset=utf-8" } });
}
