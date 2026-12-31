// Run the shipped storage bridge against an in-memory Emscripten filesystem.
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const vm = require("node:vm");
const source = readFileSync(__dirname + "/preferencias.js", "utf8")
  .replace("__CLIENT_OPTIONS__", '["showFps"]');
const dir = "/user/.otclient/";
const storage = new Map();
function tab(cast) {
  const files = new Map();
  const warning = {hidden:true};
  const bridge = vm.runInNewContext(source + "\npreferences", {
    document: {getElementById:()=>warning, querySelectorAll:()=>[], addEventListener(){}},
    window: {addEventListener(){}},
    localStorage: {getItem:k=>storage.get(k)??null, setItem:(k,v)=>storage.set(k,v)},
    FS: {
      analyzePath:()=>({exists:true}), mkdirTree(){},
      readdir:path=>[...files.keys()].filter(f=>f.startsWith(path) && !f.slice(path.length).includes("/"))
        .map(f=>f.slice(path.length)),
      readFile:path=>files.get(path),
      writeFile:(path,bytes)=>files.set(path,Buffer.from(bytes))
    }
  });
  bridge.restore(cast);
  bridge.ready();
  return {files, warning, save:bridge.store};
}
const play = tab(false);
const stale = tab(false);
const config = dir+"config.otml";
const layout = "CharMiniWindows:\n  x: 25\nshowFps: true";
play.files.set(config, Buffer.from("account: private\npassword: private\nsessionkey: private\n"+layout));
play.files.set(dir+"entrada.json",Buffer.from("private"));
play.files.set(dir+"controls/hotkeys/preset.otml",Buffer.from([255, 80]));
play.save();
assert.ok(!storage.get("canary.1525.v1.play").includes("private"));
const next = tab(false);
assert.equal(next.files.get(config).toString(),layout);
assert.deepEqual(next.files.get(dir+"controls/hotkeys/preset.otml"),Buffer.from([255,80]));
assert.equal(tab(true).files.size,0);
stale.files.set(config,Buffer.from("showFps: false"));
stale.save();
assert.equal(stale.warning.hidden,false);
assert.equal(tab(false).files.get(config).toString(),layout);
console.log("Layout, private fields, hotkeys, Play/Watch isolation and tab conflict OK");
