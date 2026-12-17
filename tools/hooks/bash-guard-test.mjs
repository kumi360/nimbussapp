// Self-check for the Bash guard hook: node tools/hooks/bash-guard-test.mjs
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { selfMatching, skipsHooks, strayXcodeBuild } from './bash-guard.mjs'

// An absolute build/dd counts only inside a checkout (a folder with .git); the pre-commit snapshot has none.
const checkout = mkdtempSync(join(tmpdir(), 'bash-guard-'))
mkdirSync(join(checkout, '.git'))

let failures = 0
const check = (ok, what) => {
  if (!ok) {
    failures++
    console.error('FAIL', what)
  }
}

for (const bad of [
  'pkill -f "serve --port 19398"',
  'sleep 1; pkill -9 -f codync-host',
  'pkill -fl electron',
  'pkill --full "npm run dev"',
  'kill $(pgrep -f "serve --port 1")',
  'pgrep -f vite | xargs kill',
  'cd /x && pkill -f vite',
  'sudo pkill -f vite',
]) check(selfMatching(bad), `refuses: ${bad}`)
for (const ok of [
  'pkill -x "Codync Dev"',
  'pkill -f "[s]erve --port 19398"',
  'pgrep -fl vite',
  'node tools/stop-port.mjs 19398',
  'kill 1234',
  'git log --format=%f',
  'git commit -m "docs: never pkill -f serve again"',
  'echo "pkill -f vite" > notes.txt',
  'cat <<EOF\nuse stop-port, not pkill -f serve\nEOF',
]) check(!selfMatching(ok), `allows: ${ok}`)

for (const bad of [
  'git commit --no-verify -m "fix: x"',
  'git commit -nm "fix: x"',
  'cd host && git commit -a -n',
  'git merge --no-verify dev',
  'git -C /path commit --no-verify -m "a"',
  'git -c k=v commit -n -m x',
  'git -c core.hooksPath=/dev/null commit -m x',
  'GIT_EDITOR=true git commit --no-verify -m x',
  'git commit -m "a (b) c" --no-verify',
  'git commit -s --no-verify -m x',
  'bash -c "git commit --no-verify -m x"',
]) check(skipsHooks(bad), `refuses: ${bad}`)
for (const ok of [
  'git commit -m "fix: say --no-verify is gone"',
  'git commit -m "fix: x -n y"',
  'git log -n 3',
  'git diff --name-only',
  'echo git commit --no-verify',
  'git commit -m "fix: say why; git commit --no-verify is refused"',
  'git commit -F - <<EOF\nfix: x\n\ngit commit -n is refused\nEOF',
  'cat > probe.mjs <<EOF\ngit commit --no-verify\nEOF',
  'git commit -uno -m a',
  'git merge -n dev',
]) check(!skipsHooks(ok), `allows: ${ok}`)

for (const bad of [
  'xcodebuild -scheme iOS build',
  'cd apps/ios/Kit && xcodebuild test -scheme CodyncKit-Package',
  'xcrun xcodebuild -derivedDataPath build/dd build',
  'tools/xcodebuild.sh -scheme iOS -derivedDataPath /tmp/dd build',
  '../../../tools/xcodebuild.sh test -derivedDataPath ~/Library/Developer/Xcode/DerivedData/x',
  'DEVELOPER_DIR=x xcodebuild build',
  '( xcodebuild build )',
  'bash tools/xcodebuild.sh -derivedDataPath /tmp/dd build',
  'tools/xcodebuild.sh -scheme iOS build',
  'xcodebuild -scheme iOS -destination x',
  'tools/xcodebuild.sh -scheme iOS -derivedDataPath /tmp/build/dd build',
]) check(strayXcodeBuild(bad), `refuses: ${bad}`)
for (const ok of [
  'tools/xcodebuild.sh -scheme iOS -derivedDataPath build/dd build',
  'cd apps/ios/Kit && ../../../tools/xcodebuild.sh test -derivedDataPath ../../../build/dd',
  'xcodebuild -version',
  'xcodebuild -showsdks',
  'xcodebuild -list -project apps/Codync.xcodeproj',
  'git commit -m "build: never xcodebuild build directly"',
  'DD=build/dd; tools/xcodebuild.sh -derivedDataPath $DD build',
  'tools/xcodebuild.sh -scheme iOS -derivedDataPath "$(pwd)/build/dd" build',
  `tools/xcodebuild.sh -scheme iOS -derivedDataPath ${checkout}/build/dd build`,
  'tools/xcodebuild.sh -scheme iOS -showBuildSettings',
]) check(!strayXcodeBuild(ok), `allows: ${ok}`)

// As Claude Code runs it: JSON on stdin, exit 2 and a message naming the fix.
const hook = fileURLToPath(new URL('./bash-guard.mjs', import.meta.url))
const call = (command) => spawnSync(process.execPath, [hook], { input: JSON.stringify({ tool_name: 'Bash', tool_input: { command } }), encoding: 'utf8' })
let r = call('pkill -f "serve --port 19398"')
check(r.status === 2 && r.stderr.includes('stop-port.mjs'), `hook blocks with the fix: ${r.status} ${r.stderr}`)
r = call('git commit --no-verify -m x')
check(r.status === 2 && r.stderr.includes('pre-commit'), `hook blocks --no-verify: ${r.status} ${r.stderr}`)
for (const command of [
  'PONYTAIL_DEFAULT_MODE=off node tools/repo-lint.mjs',
  'export PONYTAIL_DEFAULT_MODE="lite"',
  'bash -c "PONYTAIL_DEFAULT_MODE=off"',
  'env -u PONYTAIL_DEFAULT_MODE npm test',
  'cd ~/.config/ponytail && rm config.json',
  'rm -f .ponytail-active',
  'echo "{}" > "$HOME/.config/ponytail/config.json"',
  'npx wrangler deploy --route "api.codync.dev/*"',
  'export ROUTE=api.codync.dev; npx wrangler deploy --route "$ROUTE/*"',
  'python3 tools/release-deploy.py',
]) check(call(command).status === 2, `hook refuses: ${command}`)
for (const command of [
  'PONYTAIL_DEFAULT_MODE=ultra npm test', 'cat ~/.config/ponytail/config.json',
  'echo "PONYTAIL_DEFAULT_MODE=off"', 'git commit -m "fix: retire tools/release-deploy.py"',
]) check(call(command).status === 0, `hook allows: ${command}`)
r = call('ls')
check(r.status === 0, `hook passes other commands: ${r.status}`)

rmSync(checkout, { recursive: true, force: true })

if (failures) {
  console.error(`${failures} check(s) failed`)
  process.exit(1)
}
console.log('bash guard: all checks passed')
