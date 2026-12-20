// THE SECTIONS, IN ORDER. Adding, removing or reordering a section is editing
// this list; each section is its own module of data.

import { aiContext } from "./ai_context.js";
import { canvas } from "./canvas.js";
import { cli } from "./cli.js";
import { kernel } from "./kernel.js";

export const SECTIONS = [kernel, aiContext, cli, canvas];
