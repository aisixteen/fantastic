// The starter's view: an ES module the page mounts in this agent's frame.
// ctx.agent.call(payload) calls agent.py's verbs (the handlers of fa.serve);
// ctx.agent.on(fn) sees every fa.emit of this agent; ctx.reflect is its reflect, read by
// the page; ctx.fit() sizes the frame to what the body draws; ctx.page.gl(ctx, source)
// runs a gl source in the page's shared scene. Editing this file redraws the frame.
//
// A view-model and a view: StarterVM holds what is shown (a signal fed by the agent's
// replies and events); render draws it; the buttons call its commands.
import { ViewModel, signal, view } from "@fantastic/client/vm.js";

export class StarterVM extends ViewModel {
  out = signal("");

  constructor({ agent }) {
    super();
    this.agent = agent;
    this.own(
      agent.on((ev) => {
        if (ev && ev.type === "count") this.out.value = "count = " + ev.count;
      }),
    );
  }

  /** The program's `hello` verb; its reply is shown. */
  hello() {
    return this.agent.call({ type: "hello" }).then((r) => {
      if (!this.disposed) this.out.value = JSON.stringify(r);
    });
  }

  /** The program's `count` verb; the count shows when it emits it. */
  count() {
    return this.agent.call({ type: "count" });
  }
}

export function render(out, vm) {
  out.textContent = vm.out.value;
}

export function mount(ctx) {
  ctx.body.innerHTML = `<style>.py{font:14px system-ui;color:var(--fc-color-text-primary);padding:12px} button{margin-right:6px}</style>
<div class="py"><h3>python agent</h3>
<button id="h">hello</button><button id="c">count</button>
<pre id="out"></pre></div>`;
  const vm = new StarterVM({ agent: ctx.agent });
  ctx.root.getElementById("h").onclick = () => vm.hello();
  ctx.root.getElementById("c").onclick = () => vm.count();
  const off = view(ctx.root.getElementById("out"), vm, render);
  return () => {
    off();
    vm.dispose();
  };
}
