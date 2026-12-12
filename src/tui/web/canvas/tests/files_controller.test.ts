import { test } from "node:test";
import assert from "node:assert/strict";
import { FilesController } from "../src/bundles/files/files_controller.ts";
import type { FilesState } from "../src/bundles/files/files_controller.ts";
import { WatchHub } from "../src/bundles/files/file_bridge.ts";
import { FakeBridge, settle } from "./fake_bridge.ts";

// THE TREE KEEPS ITS OPEN FOLDERS (#222): the controller saves which folders are open on the
// cell's record, and a new controller started from that record opens the same folders.

/** root: src (with deep, one.ts), docs, a.txt */
function disk(): FakeBridge {
  const b = new FakeBridge();
  b.put("src/one.ts", "x\n");
  b.put("src/deep/two.ts", "y\n");
  b.put("docs/readme.md", "z\n");
  b.put("a.txt", "a\n");
  return b;
}

function controller(b: FakeBridge): { ctl: FilesController; saved: FilesState[] } {
  const saved: FilesState[] = [];
  const ctl = new FilesController({
    bridge: b,
    hub: new WatchHub(b, b.subscribe),
    selfId: "files1",
    persist: (s) => saved.push(s),
    publish: () => {},
  });
  return { ctl, saved };
}

test("start opens the saved folders and saves the record once, when the restore is done", async () => {
  const b = disk();
  const { ctl, saved } = controller(b);
  await ctl.start({ expanded: ["src", "src/deep"], selected: "src/one.ts" });
  assert.ok(ctl.model.isOpen("src") && ctl.model.isOpen("src/deep"));
  assert.equal(ctl.model.isOpen("docs"), false);
  assert.deepEqual(saved, [{ expanded: ["src", "src/deep"], selected: "src/one.ts" }], "no half-restored record is saved");
  ctl.dispose();
});

test("a saved folder that went away is dropped from the record", async () => {
  const { ctl, saved } = controller(disk());
  await ctl.start({ expanded: ["gone", "src", "gone/deeper"], selected: null });
  assert.deepEqual(saved, [{ expanded: ["src"], selected: null }]);
  ctl.dispose();
});

test("open and close are saved, and a reload from the saved record opens the same folders", async () => {
  const b = disk();
  const first = controller(b);
  await first.ctl.start({});
  await first.ctl.expand("docs");
  await first.ctl.expand("src");
  await first.ctl.expand("src/deep");
  await first.ctl.collapse("docs");
  const last = first.saved[first.saved.length - 1]!;
  assert.deepEqual(last.expanded, ["src", "src/deep"]);
  first.ctl.dispose();

  const again = controller(b);
  await again.ctl.start(last);
  assert.ok(again.ctl.model.isOpen("src") && again.ctl.model.isOpen("src/deep"));
  assert.equal(again.ctl.model.isOpen("docs"), false, "the closed folder stays closed");
  assert.deepEqual(again.saved, [{ expanded: ["src", "src/deep"], selected: null }]);
  again.ctl.dispose();
});

test("an open folder deleted on disk is saved closed", async () => {
  const b = disk();
  const { ctl, saved } = controller(b);
  await ctl.start({ expanded: ["src", "src/deep"] });
  b.remove("src/deep");
  await settle();
  assert.equal(ctl.model.isOpen("src/deep"), false);
  assert.deepEqual(saved[saved.length - 1]!.expanded, ["src"]);
  ctl.dispose();
});
