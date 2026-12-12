// Open side panel when clicking the toolbar icon
chrome.sidePanel
  .setPanelBehavior({ openPanelOnActionClick: true })
  .catch(() => {});

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.create({
    id: "omni-ask-selection",
    title: "Ask Omni Agent about selection",
    contexts: ["selection"]
  });
  chrome.contextMenus.create({
    id: "omni-summarize-page",
    title: "Summarize this page with Omni Agent",
    contexts: ["page"]
  });
});

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  if (!tab?.id) return;
  try {
    await chrome.sidePanel.open({ tabId: tab.id });
  } catch (_) {}

  const pendingPrompt =
    info.menuItemId === "omni-ask-selection"
      ? `Explain or help with this selected text:\n\n${info.selectionText || ""}`
      : "Summarize the key points of this page concisely.";

  await chrome.storage.local.set({ omniPendingPrompt: pendingPrompt });
});
