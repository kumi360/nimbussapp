import { createHash } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import pin from './provenance.json' with { type: 'json' }

// Build input only. Customer installations never resolve a PATH, npm or OpenBot binary.
export function stage(source, destination) {
  if (!source) throw new Error(`Set NIMBUS_AGENT_DESKTOP_DIR to the darwin-arm64 release directory for ${pin.commit}.`)
  for (const [name, { sha256, size }] of Object.entries(pin.binaries)) {
    const bytes = readFileSync(join(source, name))
    if (bytes.length !== size || createHash('sha256').update(bytes).digest('hex') !== sha256) {
      throw new Error(`Unexpected ${name} binary. Expected ${pin.commit} for ${pin.target}.`)
    }
    writeFileSync(join(destination, name), bytes, { mode: 0o755 })
  }
}
