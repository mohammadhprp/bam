chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.create({ id: "bam-review", title: "Review download in BAM", contexts: ["link"] });
});
chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId !== "bam-review" || typeof info.linkUrl !== "string") return;
  let url;
  try { url = new URL(info.linkUrl); } catch { return; }
  if (!["https:", "http:"].includes(url.protocol) || url.username || url.password || url.href.length > 8192) return;
  chrome.runtime.sendNativeMessage("io.github.mohammadhprp.bam", { url: url.href }, (reply) => {
    const ok = !chrome.runtime.lastError && reply?.ok === true;
    const props = Number.isInteger(tab?.id) ? { tabId: tab.id } : {};
    chrome.action.setBadgeText({ ...props, text: ok ? "OK" : "!" });
    chrome.action.setBadgeBackgroundColor({ ...props, color: ok ? "#3a7653" : "#ca3030" });
    chrome.action.setTitle({ ...props, title: ok ? "Review this link in BAM" : "Open BAM and enable local control first" });
  });
});
