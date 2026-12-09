import { DeleteAccountPrompt } from './DeleteAccountPrompt'
import { JoinAccountPrompt } from './JoinAccountPrompt'
import { MoveComputerPrompt } from './MoveComputerPrompt'

/** What may come up over the chat window once it's `ready` (past the welcome and setup). */
export function MainPrompts({ ready }: { ready: boolean }) {
  return ready ? <><MoveComputerPrompt /><JoinAccountPrompt /><DeleteAccountPrompt /></> : null
}
