import { generateKeyPairSync } from 'node:crypto'
import { readFile, rm } from 'node:fs/promises'
import { join } from 'node:path'
import { safeStorage } from 'electron'
import { deviceDir } from '../environment'
import { readSealedStrict, writeFileAtomic, writeSealedStrict } from '../sealed-file'
import { b64url, privateKey, rawPublic, unb64url, type DeviceKey } from '../channel/crypto'

// The servers this Mac lets operate it (NB-003 F table, "Enrollment"): sealed in `device-servers.bin`, never synced,
// one Ed25519 key per server so no server can act with another's enrollment.

export interface ServerRecord {
  /** The server's stable computer ID, pinned from its SSH management profile. */
  computerId: string
  /** The server's Ed25519 key (b64url) that must sign every channel handshake. */
  signKey: string
  name: string
  /** The SSH management profile enrollment went through (in the server profile's `ssh-profiles.json`). */
  profileId: string
  /** This Mac's private key for that server only: the raw 32-byte Ed25519 seed, b64url. */
  seed: string
  /** Where to dial it, from the server's offer (`service::addresses`). */
  urls: string[]
  /** The one-time, key-bound code until the first channel pairs it. */
  code: string | null
}

const file = join(deviceDir, 'device-servers.bin')

const ED25519_SEED = 32

export function newSeed(): string {
  const { privateKey: key } = generateKeyPairSync('ed25519')
  const der = key.export({ format: 'der', type: 'pkcs8' })
  return b64url(der.subarray(der.length - ED25519_SEED))
}

export function deviceKey(record: Pick<ServerRecord, 'seed'>): DeviceKey {
  const key = privateKey(unb64url(record.seed))
  return { key, pub: rawPublic(key) }
}

/** The b64url public key the server knows this Mac by. */
export const publicKey = (record: Pick<ServerRecord, 'seed'>) => b64url(deviceKey(record).pub)

const isRecord = (value: unknown): value is ServerRecord => {
  const r = value as Partial<ServerRecord> | null
  return !!r && typeof r.computerId === 'string' && typeof r.signKey === 'string' && typeof r.name === 'string'
    && typeof r.profileId === 'string' && typeof r.seed === 'string' && Array.isArray(r.urls) && r.urls.every((u) => typeof u === 'string')
    && (r.code === null || typeof r.code === 'string')
}

/** The saved servers, less any key a Disconnect revoked but couldn't remove from the sealed file. Only a missing file
 *  is an empty list: one that can't be read, unsealed or parsed (or any damaged record) throws, so the caller never
 *  writes over the grants it holds. */
export async function loadServers(): Promise<ServerRecord[]> {
  const text = await readSealedStrict(file)
  if (text === null) return []
  const records = parseServers(text)
  const revoked = await readRevoked()
  return records.filter((r) => !revoked.has(publicKey(r)))
}

function parseServers(text: string): ServerRecord[] {
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch {
    throw new Error('The connected servers file is damaged.')
  }
  const records: unknown[] = Array.isArray(parsed) ? parsed : []
  if (!Array.isArray(parsed) || !records.every(isRecord)) throw new Error('The connected servers file is damaged.')
  return records
}

/** Keys are written only sealed by the login keychain: without it, nothing is saved and enrollment fails closed.
 *  The list is replaced whole or not at all, and only once the revocations are readable. A revocation the written
 *  list no longer holds is done, so its marker goes. */
export async function saveServers(records: ServerRecord[]) {
  if (!safeStorage.isEncryptionAvailable()) throw new Error("This Mac's keychain is unavailable, so Nimbus can't keep the server's key safe.")
  const revoked = await readRevoked()
  await writeSealedStrict(file, JSON.stringify(records))
  if (revoked.size === 0) return
  const kept = records.map(publicKey).filter((key) => revoked.has(key))
  try {
    await writeRevoked(kept)
  } catch (error) {
    console.error('device: could not tidy the revoked keys', error)
  }
}

// A Disconnect that couldn't rewrite the sealed file (keychain locked, disk error) marks just that key as revoked, in
// a plain file beside it: only public keys, so it needs no keychain. Every other server keeps its grant.
const revokedFile = join(deviceDir, 'device-revoked.json')

async function readRevoked(): Promise<Set<string>> {
  // A marker that can't be read or is damaged can't be honored: no saved server is trusted until it's fixed.
  let value: unknown
  try {
    value = JSON.parse(await readFile(revokedFile, 'utf8'))
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return new Set()
    throw new Error(`The revoked servers list couldn't be read: ${error instanceof Error ? error.message : String(error)}`)
  }
  const keys: unknown[] = Array.isArray(value) ? value : []
  if (!Array.isArray(value) || !keys.every((v): v is string => typeof v === 'string')) {
    throw new Error("The revoked servers list couldn't be read: it is damaged.")
  }
  return new Set(keys)
}

async function writeRevoked(keys: string[]) {
  if (keys.length === 0) return rm(revokedFile, { force: true })
  await writeFileAtomic(revokedFile, JSON.stringify(keys))
}

/** Marks one server's key as revoked so it never loads again, whatever the sealed file still holds. */
export async function markRevoked(record: Pick<ServerRecord, 'seed'>) {
  // An unreadable list isn't overwritten: the other markers in it would be lost.
  const revoked = await readRevoked()
  revoked.add(publicKey(record))
  await writeRevoked([...revoked])
}
