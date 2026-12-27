const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const manifest = JSON.parse(fs.readFileSync(path.join(__dirname,"../chromium/manifest.json"), "utf8"));
assert.deepEqual(manifest.permissions.sort(), ["contextMenus","nativeMessaging"]);
assert.equal(manifest.host_permissions, undefined);
assert.equal(manifest.content_scripts, undefined);
let install, clicked, nativeCalls=[], menu, badge;
const chrome = {
  runtime: {
    onInstalled: {addListener: cb => { install=cb; }},
    sendNativeMessage: (name,payload,cb) => {nativeCalls.push({name,payload}); cb({ok:true});}
  },
  contextMenus: {
    create: props => {menu=props;},
    onClicked: {addListener: cb => {clicked=cb;}}
  },
  action: {
    setBadgeText: props => {badge=props;},
    setBadgeBackgroundColor: () => {},
    setTitle: () => {}
  }
};
vm.runInNewContext(fs.readFileSync(path.join(__dirname,"../chromium/background.js"),"utf8"), {chrome, URL});
install();
assert.equal(menu.id, "bam-review");
assert.equal(JSON.stringify(menu.contexts), '["link"]');
assert.equal(nativeCalls.length,0);
for(const linkUrl of ["file:///etc/passwd","https://secret@example.invalid/path","javascript:void(0)","https://x.invalid/"+"a".repeat(9000)]) {
  clicked({menuItemId:"bam-review",linkUrl},{id:42});
}
clicked({menuItemId:"unrelated-menu",linkUrl:"https://example.invalid/a"}, {id:42});
assert.equal(nativeCalls.length,0);
clicked({menuItemId:"bam-review",linkUrl:"https://example.invalid/a"}, {id:42});
assert.equal(nativeCalls.length,1);
assert.equal(nativeCalls[0].name, "io.github.mohammadhprp.bam");
assert.equal(JSON.stringify(nativeCalls[0].payload), '{"url":"https://example.invalid/a"}');
assert.equal(badge.text,"OK");
assert.equal(badge.tabId,42);
console.log("Chromium menu handoff: all checks passed");
