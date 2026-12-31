// THE TERMINAL CHANNEL'S renderer (`export function mount(ctx)`, #1468): what the agent is there for, and the rights it
// holds, by agent. They are its reflect's `can`: what the person does in the terminal UI goes out as this agent, so
// these lines are all that it may do. The agent does not say whether a terminal UI is attached, so neither does its view.
import { ReadingVM, head, mountView, rights, rightsOf, section } from "@fantastic/client/agent_view.js";

/** What the view shows of the reflect. */
export const channelShape = (r) => ({ rights: rightsOf(r["can"]) });

const draw = (s) => [
  head({ title: "Terminal UI", sub: "What a person does in the terminal UI goes out as this agent, within its rights." }),
  section({ key: "rights", title: "Rights", count: s.rights.length }, rights(s.rights)),
];

export const mount = (ctx) => mountView(ctx, new ReadingVM(ctx, { shape: channelShape, args: { tree: "none" } }), draw);
