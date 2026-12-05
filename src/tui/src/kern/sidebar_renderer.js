// THE SIDEBAR'S RENDERER (`sidebar.tools`, #871): the left column as a row of its children. A plain
// ES module the page mounts (`export function mount(ctx)`, no imports, no build). The sidebar's
// `reflect` (`ctx.reflect`) names its children, left to right, as `parts` (their ids, the kernel
// list first, then the agent list); each child's own renderer is mounted in a part of its own
// (`ctx.page.mount`). The first parts are as wide as they draw, the last one takes the rest.

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0}
.row{height:100%;display:flex;flex-direction:row;min-height:0}
.part{flex:0 0 auto;min-width:0;min-height:0;display:flex;flex-direction:column}
.part:last-child{flex:1 1 auto;overflow:hidden}
`;

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = STYLE;
  ctx.root.appendChild(style);
  var row = document.createElement("div");
  row.className = "row";
  ctx.body.appendChild(row);
  var parts = ctx.reflect && Array.isArray(ctx.reflect.parts) ? ctx.reflect.parts : [];
  var offs = parts.map(function (id) {
    var part = document.createElement("div");
    part.className = "part";
    part.setAttribute("data-agent", String(id));
    row.appendChild(part);
    return ctx.page.mount(String(id), part);
  });
  return function () { offs.forEach(function (off) { if (typeof off === "function") off(); }); };
}
