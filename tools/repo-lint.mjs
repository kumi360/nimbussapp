#!/usr/bin/env node
// Repository rules no language linter reaches (docs/guides/clean-code.md#lint-rules), as fast `git grep` checks over
// tracked files. Each message names the fix. `--staged` checks only the files the commit changes, as the index holds
// them (a merge: only those that differ from both sides), and adds the checks that read the staged diff; the
// pre-commit hook runs it that way, CI over the whole tree.
import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

/** The checks. `grep` ones list `path:line:text` matches of `pattern` in `paths`; `run` ones return findings. */
export const CHECKS = [
  {
    name: 'tracing-error-format',
    // `error = %e`, `err = ?e`, and the shorthand `%error` / `?e` as a macro argument.
    pattern: String.raw`(^|[^A-Za-z_])(error|err|e) = (%|\?[A-Za-z_])|[(,]\s*[%?](e|err|error)\s*[,)]`,
    paths: ['host/*.rs'],
    message: 'Log an error as `error = format!("{e:#}")`: `%e` / `?e` drop anyhow\'s context chain (AGENTS.md; docs/guides/logging.md).',
  },
  {
    name: 'agent-file-length',
    run: (src) => tooLong(src, ['AGENTS.md', 'CLAUDE.md', 'GEMINI.md'], 110),
    message: 'AGENTS.md (and its symlinks CLAUDE.md/GEMINI.md) holds only rules needed on every task: move reference detail into docs/ and leave a one-line pointer.',
  },
  {
    name: 'agent-brands',
    run: (src) => brandDrift(src),
    message: "Keep the agents' brand tables the same (ids, colors, gradient stops and directions) in desktop `components/agent-brands.ts` and CodyncKit `Design/AgentBrand.swift`, each row written like the table's others (docs/design/visual-language.md#agent-logos).",
  },
  {
    name: 'nimbus-upstream-leak',
    pattern: String.raw`(leepokai/(Codync|codync-[a-z]+)|discord\.codync\.dev|POSTHOG_CLI_API_KEY|cua-driver)`,
    paths: ['.github/workflows', '.claude/workflows', '.claude/skills', '.agents/skills', '.githooks'],
    message: 'Remove upstream Codync publish/Discord/PostHog/cua-driver references from active Nimbus CI, hooks, and workflow skills (docs/nimbus/START-HERE.md).',
  },
]

/** A gradient's direction as `start>end`, in iOS `UnitPoint` names. */
const DEFAULT_DIRECTION = 'bottomLeading>topTrailing'
/** CSS `to top right` as `bottomLeading>topTrailing`. */
const cssDirection = (to) => {
  const words = to.replace(/^to /, '').split(' ')
  const flip = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' }
  const point = (vertical, side) => {
    const horizontal = side && (side === 'left' ? 'leading' : 'trailing')
    return vertical ? vertical + (horizontal ? horizontal[0].toUpperCase() + horizontal.slice(1) : '') : horizontal
  }
  const vertical = words.find((w) => w === 'top' || w === 'bottom')
  const side = words.find((w) => w === 'left' || w === 'right')
  return `${point(vertical && flip[vertical], side && flip[side])}>${point(vertical, side)}`
}
/** `#D97757`, `0xD97757` and `0xFFD97757` all as `D97757`. */
const hexes = (list) => list.split(',').map((c) => c.trim().slice(-6).toUpperCase())
/** Each brand as `id color [stops direction]`. */
const brandRows = (text, pattern, row) => [...text.matchAll(pattern)].map((m) => {
  const { id, color, stops, direction } = row(m)
  return [id, hexes(color)[0], ...(stops ? [hexes(stops).join(','), direction] : [])].join(' ')
})
const BRAND_TABLES = {
  'apps/desktop/src/renderer/components/agent-brands.ts': (text) => brandRows(text,
    /^\s*'?([\w-]+)'?: \{ color: '(#\w+)'(?:, gradient: 'linear-gradient\((to [a-z ]+), ([^)]+)\)')? \},?$/gm,
    ([, id, color, to, stops]) => ({ id, color, stops, direction: to && cssDirection(to) })),
  'apps/ios/Kit/Sources/CodyncKit/Design/AgentBrand.swift': (text) => brandRows(text,
    /"([\w-]+)": AgentBrand\(color: (0x\w+)(?:, gradient: \[([^\]]+)\](?:, start: \.(\w+), end: \.(\w+))?)?\)/g,
    ([, id, color, stops, start, end]) => ({ id, color, stops, direction: start ? `${start}>${end}` : DEFAULT_DIRECTION })),
}

/** The brands a table has and another lacks, as `file: row`, once any of the tables changes. */
const brandDrift = (src) => {
  const files = Object.keys(BRAND_TABLES)
  if (!src.files(files).length) return []
  const tables = files.map((file) => new Set(BRAND_TABLES[file](src.read(file))))
  const unread = files.filter((_, i) => !tables[i].size).map((file) => `${file}: no brand rows read`)
  return unread.length ? unread : files.flatMap((file, i) => [...tables[i]].filter((row) => tables.some((other) => !other.has(row))).map((row) => `${file}: ${row}`))
}

const tooLong = (src, files, limit) => src.files(files).flatMap((file) => {
  const text = src.read(file)
  if (text === null) return []
  const lines = text.split('\n').length - 1
  return lines > limit ? [`${file}: ${lines} lines (limit ${limit})`] : []
})

/** What the checks read: the working tree, or with `staged` the index and only the files the commit changes. */
const source = (cwd, staged) => {
  const git = (args, { emptyOnNoMatch = false } = {}) => {
    try {
      return execFileSync('git', args, { cwd, encoding: 'utf8', maxBuffer: 64 << 20 })
    } catch (error) {
      // git grep exits 1 when nothing matches.
      if (emptyOnNoMatch && error.status === 1) return ''
      throw error
    }
  }
  const lines = (text) => text.split('\n').filter(Boolean)
  const merging = staged && git(['rev-parse', '-q', '--verify', 'MERGE_HEAD'], { emptyOnNoMatch: true }) !== ''
  /** The files matching `paths` the commit changes; in a merge only those that differ from both sides. */
  const changed = (paths) => {
    const ours = lines(git(['diff', '--cached', '--name-only', '--diff-filter=d', '--', ...paths]))
    if (!merging) return ours
    const theirs = new Set(lines(git(['diff', '--cached', '--name-only', 'MERGE_HEAD', '--', ...paths])))
    return ours.filter((file) => theirs.has(file))
  }
  return {
    /** The files of `paths` to check (paths without glob characters): existing ones, or the changed ones when staged. */
    files: (paths) => (staged ? changed(paths) : paths.filter((file) => existsSync(join(cwd, file)))),
    /** `git grep -n -E` output lines; tracked and new files, or the staged changed files from the index. */
    grep(pattern, paths, extra = []) {
      if (!staged) {
        const existing = paths.filter((p) => p.includes('*') || existsSync(join(cwd, p)))
        if (!existing.length) return []
        return lines(git(['grep', '--untracked', '-n', ...extra, '-E', pattern, '--', ...existing], { emptyOnNoMatch: true }))
      }
      const files = changed(paths)
      if (!files.length) return []
      return lines(git(['--literal-pathspecs', 'grep', '--cached', '-n', ...extra, '-E', pattern, '--', ...files], { emptyOnNoMatch: true }))
    },
    /** A file's text, from the index when staged; null when absent. */
    read: (file) => {
      if (staged) {
        try {
          return git(['show', `:${file}`])
        } catch {
          return null
        }
      }
      const full = join(cwd, file)
      return existsSync(full) ? readFileSync(full, 'utf8') : null
    },
    /** The staged diff of `paths`, without context. */
    stagedDiff: (paths) => git(['diff', '--cached', '-U0', '--', ...paths]).split('\n'),
  }
}

/** Every finding as `[check, lines]`, for the checks that apply. */
export const lint = (cwd, { staged = false } = {}) => {
  const src = source(cwd, staged)
  return CHECKS.filter((check) => staged || !check.staged).flatMap((check) => {
    const found = check.run ? check.run(src) : src.grep(check.pattern, check.paths)
    return found.length ? [[check, found]] : []
  })
}

const main = () => {
  const staged = process.argv.includes('--staged')
  const cwd = execFileSync('git', ['rev-parse', '--show-toplevel'], { encoding: 'utf8' }).trim()
  const findings = lint(cwd, { staged })
  for (const [check, found] of findings) {
    console.error(`${check.name}: ${check.message}`)
    for (const line of found) console.error(`  ${line}`)
  }
  if (findings.length) process.exit(1)
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) main()
