// Extracts clean page context when requested by the Omni Agent side panel
chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === "OMNI_GET_PAGE_CONTEXT") {
    const selection = window.getSelection ? window.getSelection().toString() : "";
    const text = (document.body?.innerText || "").replace(/\s+/g, " ").trim().slice(0, 6000);
    sendResponse({
      url: window.location.href,
      title: document.title,
      selection,
      text
    });
  }
  return true;
});
