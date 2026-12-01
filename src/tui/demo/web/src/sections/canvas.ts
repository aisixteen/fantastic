import type { Section } from "../model.ts";

export const canvas: Section = {
  id: "canvas",
  title: "How the canvas works",
  blurb: "One kernel; the page is a thin client, cells are frames of host agents",
  scenes: [
    {
      id: "kernels",
      title: "The page is a thin client",
      nodes: [
        { id: "page", label: "canvas page", sub: "thin client, in the browser", kind: "ui", w: 200, wide: { x: 220, y: 110 }, tall: { x: 100, y: 61 }, h: 72 },
        { id: "leg", label: "web_ws", sub: "the leg", kind: "agent", w: 150, wide: { x: 500, y: 110 }, tall: { x: 280, y: 61 } },
        { id: "host", label: "kernel", sub: "fantastic canvas", kind: "kernel", wide: { x: 780, y: 110 }, tall: { x: 460, y: 61 } },
        { id: "canvas", label: "canvas", sub: "frames · state", kind: "agent", w: 150, wide: { x: 130, y: 300 }, tall: { x: 110, y: 228 } },
        { id: "bus", label: "page bus", sub: "post · on", kind: "ui", w: 150, wide: { x: 310, y: 300 }, tall: { x: 280, y: 228 } },
        { id: "aicell", label: "AI cell", sub: "ai_core", kind: "ai", w: 140, wide: { x: 690, y: 300 }, tall: { x: 330, y: 365 } },
        { id: "term", label: "terminal", sub: "exec PTY", kind: "agent", w: 140, wide: { x: 870, y: 300 }, tall: { x: 480, y: 365 } },
        { id: "popup", label: "action popup", sub: "double-click", kind: "ui", w: 160, wide: { x: 130, y: 470 }, tall: { x: 110, y: 532 } },
        { id: "you", label: "you", kind: "human", wide: { x: 360, y: 470 }, tall: { x: 330, y: 532 } },
      ],
      edges: [
        { id: "e_ws", from: "page", to: "leg" },
        { id: "e_leg", from: "leg", to: "host" },
        { id: "t_c", from: "host", to: "canvas", tree: true },
        { id: "t_bus", from: "page", to: "bus", tree: true },
        { id: "t_ai", from: "host", to: "aicell", tree: true },
        { id: "t_term", from: "host", to: "term", tree: true },
        { id: "e_dbl", from: "you", to: "popup" },
        { id: "e_pop", from: "popup", to: "canvas" },
      ],
      steps: [
        {
          caption: "fantastic canvas serves a thin page: one socket to its web_ws leg. The page runs no kernel and holds no records, grants or routing of its own.",
          focus: ["page", "host"],
        },
        {
          caption: "Every call from the page is a web_call to the canvas agent: acked now, its result later.",
          show: ["leg", "e_ws", "e_leg"],
          flow: [{ edge: "e_ws", label: "web_call" }, { edge: "e_leg", label: "web_call" }],
        },
        {
          caption: "Each cell is a frame drawn by its agent's renderer, in its own shadow root: a terminal, an AI, a py_agent panel.",
          show: ["aicell", "term", "t_ai", "t_term"],
          focus: ["aicell", "term"],
        },
        {
          caption: "The canvas is an agent on the host: it moves, deletes and exports its cells under its own grants. Renderers share live data over the page bus, which the kernel never sees.",
          show: ["canvas", "bus", "t_c", "t_bus"],
          focus: ["canvas", "bus"],
        },
        {
          caption: "An AI cell drives the canvas itself: it asks around for its neighbours, then makes, moves and wires cells; the page redraws from the kernel's events.",
          flow: [
            { edge: "t_ai", label: "send", back: true },
            { edge: "t_c", label: "around" },
            { edge: "e_leg", label: "agent_updated", back: true },
            { edge: "e_ws", label: "event", back: true },
          ],
        },
        {
          caption: "Double-click anywhere: the action popup asks the canvas to make a new agent on that spot.",
          show: ["you", "popup", "e_dbl", "e_pop"],
          flow: [{ edge: "e_dbl", label: "double-click" }, { edge: "e_pop", label: "web_call create" }],
        },
      ],
    },
  ],
};
