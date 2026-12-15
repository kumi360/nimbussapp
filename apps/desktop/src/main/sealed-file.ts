import { randomBytes } from 'node:crypto'
import { promises as fs } from 'node:fs'
import { basename, dirname, join } from 'node:path'
import { safeStorage } from 'electron'

/** Secrets at rest: sealed with the OS keychain when it's available, owner-only either way. */

const KEYCHAIN_UNAVAILABLE = "This Mac's keychain is unavailable."

/** The file's text, or null when it's missing or unreadable (logged as `what`). */
export async function readSealed(path: string, what: string): Promise<string | null> {
  try {
    const sealed = await readIfPresent(path)
    if (sealed === null) return null
    return safeStorage.isEncryptionAvailable() ? safeStorage.decryptString(sealed) : sealed.toString('utf8')
  } catch (error) {
    console.error(`could not read ${what}`, error)
    return null
  }
}

/** The file's text, or null only when it doesn't exist. A read failure, a locked keychain, a failed unseal or a file
 *  that was never sealed throws: a caller never takes a file it couldn't unseal for one that isn't there, nor plain
 *  text for a sealed secret. */
export async function readSealedStrict(path: string): Promise<string | null> {
  const sealed = await readIfPresent(path)
  if (sealed === null) return null
  if (!safeStorage.isEncryptionAvailable()) throw new Error(KEYCHAIN_UNAVAILABLE)
  const text = safeStorage.decryptString(sealed)
  // The keychain passes unsealed bytes through unchanged; real ciphertext never unseals to itself.
  if (text === sealed.toString('utf8')) throw new Error('The file is not sealed.')
  return text
}

export async function writeSealed(path: string, text: string) {
  const data = safeStorage.isEncryptionAvailable() ? safeStorage.encryptString(text) : Buffer.from(text)
  await writeFileAtomic(path, data)
}

/** Seals `text` or throws without touching the file: never written in plain text. */
export async function writeSealedStrict(path: string, text: string) {
  if (!safeStorage.isEncryptionAvailable()) throw new Error(KEYCHAIN_UNAVAILABLE)
  await writeFileAtomic(path, safeStorage.encryptString(text))
}

/** Replaces `path` whole or not at all: an owner-only temp file in the same directory, flushed, then renamed over it.
 *  A failed or cut-off write leaves the previous file as it was and removes the temp file (best effort). */
export async function writeFileAtomic(path: string, data: string | Buffer) {
  const dir = dirname(path)
  await fs.mkdir(dir, { recursive: true })
  const temp = join(dir, `.${basename(path)}.${randomBytes(8).toString('hex')}.tmp`)
  try {
    const handle = await fs.open(temp, 'wx', 0o600)
    try {
      await handle.writeFile(data)
      await handle.sync()
    } finally {
      await handle.close()
    }
    await fs.rename(temp, path)
  } catch (error) {
    await fs.rm(temp, { force: true }).catch((cleanup: unknown) => console.error('could not remove a temp file', cleanup))
    throw error
  }
}

async function readIfPresent(path: string): Promise<Buffer | null> {
  try {
    return await fs.readFile(path)
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return null
    throw error
  }
}
