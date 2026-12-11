// THE SIDEBAR'S RENDERER (`sidebar.tools`, #871, #904): the left column as a row of its children. A
// plain ES module the page mounts (`export function mount(ctx)`, no imports, no build). The sidebar's
// `reflect` (`ctx.reflect`) names its children, left to right, as `parts` (their ids, the kernel
// list first, then the agent list); each child's own renderer is mounted in a part of its own
// (`ctx.page.mount`). Each part has its own show/hide control: hidden, it is a narrow strip with the
// control alone (its renderer stays mounted, only not drawn), and the column is as wide as what is
// shown, so the page's canvas takes the width it frees.

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%}
.view{height:100%;margin:0;overflow:visible}
.row{height:100%;display:flex;flex-direction:row;min-height:0;width:max-content}
.part{flex:0 0 auto;min-width:0;min-height:0;height:100%;display:flex;flex-direction:column;border-right:1px solid var(--fc-color-line-button)}
.part:last-child{width:320px;border-right:0}
.part .tog{flex:none;height:28px;display:flex;align-items:center;gap:6px;padding:0 8px;border:0;background:transparent;color:var(--fc-color-text-muted);font:600 11px/1 var(--fc-font-family-mono);text-transform:uppercase;letter-spacing:.5px;cursor:pointer;text-align:left}
.part .tog:hover{background:var(--fc-color-surface-hover)}
.part .tog:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:-2px}
.part .slot{flex:1 1 auto;min-height:0;min-width:0}
.part[data-open="false"]{width:28px}
.part[data-open="false"] .slot{display:none}
.part[data-open="false"] .tog{padding:0;justify-content:center}
.part[data-open="false"] .tog .nm{display:none}
`;

// THE PARTS this renderer draws (`data-part`, #921): a child's show/hide control and the slot its
// renderer is mounted in, each with the child's `data-agent`; the part around them is named by the
// child's id (`data-part="<id>"`, as `reflect` names it).
var PARTS = ["show-hide", "slot"];

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = STYLE;
  ctx.root.appendChild(style);
  var row = document.createElement("div");
  row.className = "row";
  ctx.body.appendChild(row);
  var parts = ctx.reflect && Array.isArray(ctx.reflect.parts) ? ctx.reflect.parts : [];
  var offs = parts.map(function (id) {
    id = String(id);
    var part = document.createElement("div");
    part.className = "part";
    part.setAttribute("data-part", id);
    var tog = document.createElement("button");
    tog.className = "tog";
    tog.setAttribute("type", "button");
    tog.setAttribute("data-agent", id);
    tog.setAttribute("data-part", "show-hide");
    var glyph = document.createElement("span");
    glyph.className = "gl";
    var nm = document.createElement("span");
    nm.className = "nm";
    nm.textContent = id;
    tog.appendChild(glyph);
    tog.appendChild(nm);
    var slot = document.createElement("div");
    slot.className = "slot";
    slot.setAttribute("data-agent", id);
    slot.setAttribute("data-part", "slot");
    part.appendChild(tog);
    part.appendChild(slot);
    row.appendChild(part);
    var open = true;
    function draw() {
      part.setAttribute("data-open", open ? "true" : "false");
      tog.setAttribute("aria-expanded", open ? "true" : "false");
      tog.setAttribute("aria-label", (open ? "Hide " : "Show ") + id);
      tog.setAttribute("title", (open ? "Hide " : "Show ") + id);
      glyph.textContent = open ? "‹" : "›";
    }
    tog.addEventListener("click", function () {
      open = !open;
      draw();
    });
    draw();
    return ctx.page.mount(id, slot);
  });
  return function () { offs.forEach(function (off) { if (typeof off === "function") off(); }); };
}
