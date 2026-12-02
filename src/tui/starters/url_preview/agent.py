"""A URL preview: a python agent whose renderer holds an <iframe> on one URL.

The canvas page itself frames nothing; this agent's own renderer (renderer.js) puts
the iframe in its frame body. A site that forbids framing will not show (the
browser's own rule). `open {url}` from the AI or another agent points it elsewhere;
the renderer's address bar reaches the same handler through its web_call.
"""
import fantastic_agent as fa

SCHEMES = ("http://", "https://", "file://")
url = ""


def open_url(p):
    global url
    u = str(p.get("url") or "").strip()
    if not u.startswith(SCHEMES):
        return {"error": f"not a URL this preview shows: {u!r}", "reason": "bad_url", "hint": "give an http, https or file URL"}
    url = u
    fa.emit({"type": "url", "url": url})  # the renderer follows (ctx.agent.on)
    return {"url": url}


def current(p):
    return {"url": url}


fa.serve({"open": open_url, "url": current}, web={"open": open_url, "url": current})
