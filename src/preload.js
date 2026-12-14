const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('deck', {
  get: () => ipcRenderer.invoke('deck:get'),
  action: data => ipcRenderer.invoke('deck:action', data),
  bounds: rectangles => ipcRenderer.send('deck:bounds', rectangles),
  subscribe: callback => ipcRenderer.on('deck:state', (_event, state) => callback(state)),
});
