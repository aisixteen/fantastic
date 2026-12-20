// The entry: mount the demo on `#demo` with the sections in order.

import { mount } from "./app.js";
import { SECTIONS } from "./sections/index.js";

const root = document.getElementById("demo");
if (root) mount(root, SECTIONS);
