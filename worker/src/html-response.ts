const opaque = (tag: string) => tag.trim().replace(/^W\//, "");

/** Serves one constant page and answers 304 when the browser already holds it. */
export function htmlResponder(html: string): (req?: Request) => Response {
  let etag = "";
  return (req) => {
    if (!etag) {
      let hash = 0x811c9dc5;
      for (let i = 0; i < html.length; i++) hash = Math.imul(hash ^ html.charCodeAt(i), 0x01000193);
      etag = `W/"${(hash >>> 0).toString(16)}-${html.length.toString(16)}"`;
    }
    // A 304 needs the content type too: the security headers choose the page's CSP from it.
    const headers = { "content-type": "text/html; charset=utf-8", "cache-control": "no-cache", etag };
    const held = req?.headers.get("if-none-match")?.split(",").map(opaque) ?? [];
    return held.includes(opaque(etag)) ? new Response(null, { status: 304, headers }) : new Response(html, { headers });
  };
}
