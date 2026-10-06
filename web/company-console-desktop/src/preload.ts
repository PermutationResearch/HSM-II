import { contextBridge, ipcRenderer } from "electron";

contextBridge.exposeInMainWorld("hsmDesktop", {
  platform: process.platform,
  openSignInBrowser: () => ipcRenderer.invoke("hsm:open-sign-in-browser"),
});
