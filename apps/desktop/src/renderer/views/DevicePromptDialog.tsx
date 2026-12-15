import { useEffect, useState } from 'react'
import type { DevicePrompt } from '@shared/ipc'
import { Dialog, type DialogAction } from '../components/Overlay'
import { useTr } from '../lib/use-language'

/** The device role's questions (`device/runtime.ts`) in the chat window's own dialog: the opt-in that names a pinned
 *  server and its full ID, Disconnect, and their outcomes. Escape, the dim and the focused button all decline. */
export function DevicePromptDialog() {
  const tr = useTr()
  const [prompt, setPrompt] = useState<DevicePrompt | null>(null)
  useEffect(() => {
    const read = () => void window.codync.app.devicePrompt().then(setPrompt)
    read()
    return window.codync.app.onCommand((c) => {
      if (c.kind === 'devicePrompt') read()
    })
  }, [])
  const answer = (yes: boolean) => {
    if (prompt) window.codync.app.answerDevicePrompt(prompt.token, yes)
  }
  const content = prompt ? describe(prompt, tr, () => answer(true)) : null
  return (
    <Dialog
      open={content !== null}
      title={content?.title ?? ''}
      message={content?.message}
      actions={content?.actions ?? []}
      cancel={content?.cancel}
      onCancel={() => answer(false)}
      onClose={() => setPrompt(null)}
    />
  )
}

// Callers translate the sentence, then insert names (a second pass would also translate a server named "Allow").
function describe(prompt: DevicePrompt, tr: (text: string) => string, yes: () => void) {
  // The ID first: a name is free text and may itself hold "{id}".
  const named = (text: string) => tr(text).replaceAll('{id}', 'computerId' in prompt ? prompt.computerId : '').replaceAll('{name}', 'name' in prompt ? prompt.name : '')
  switch (prompt.kind) {
    case 'allow':
      return {
        title: named('Allow {name} to use this Mac?'),
        message: named("Server ID {id}. {name} will be able to see this Mac's screen and use its mouse and keyboard when someone asks it to. macOS will ask you to allow Nimbus in Privacy & Security → Accessibility and Screen Recording. You can disconnect it at any time from the Nimbus menu."),
        actions: [{ title: 'Allow', action: yes }] satisfies DialogAction[],
        cancel: 'Not Now',
      }
    case 'disconnect':
      return {
        title: named('Disconnect {name}?'),
        message: named('Server ID {id}. {name} will stop using this Mac at once. To use it again, choose it under "Let a server use this Mac".'),
        actions: [{ title: 'Disconnect', destructive: true, action: yes }] satisfies DialogAction[],
        cancel: 'Cancel',
      }
    case 'notice':
      return { title: prompt.title, message: prompt.message, actions: [] satisfies DialogAction[], cancel: 'OK' }
  }
}
