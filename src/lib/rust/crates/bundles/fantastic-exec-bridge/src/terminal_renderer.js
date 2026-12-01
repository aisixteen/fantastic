// exec_bridge's renderer: the page's own terminal (xterm in ctx.root, the shared WebGL
// atlas), driving this agent through its `web_call` (start, write, ack, resize, status,
// output, paste_image, interrupt). The page's terminal service is the whole drawing.
export const mount = (ctx) => ctx.page.terminal(ctx);
