import { app, dialog } from 'electron'
import { role } from '../environment'

// No usable role: open nothing, start nothing, say why once and quit (NB-003 A2).
const message = role === 'invalid'
  ? "This Mac's Nimbus setup can't be read. Ask the owner to install it again."
  : "This Mac hasn't been set up. Ask the owner to install it."

void app.whenReady().then(() => {
  dialog.showMessageBoxSync({ type: 'warning', message, buttons: ['Quit'] })
  app.exit(0)
})
