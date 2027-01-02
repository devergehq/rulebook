// The page in a real browser, on throwaway stores: set the passphrase from the link, decide two rules, and then
// the same page run by the Millryte app, which this plays. Needs macOS, Chrome and Node 22 or later. Chrome shows no
// window, has a new profile in the throwaway folder, uses no keychain, and finds no other computer.
//   node tests/page.mjs [path to the rulebook binary]
// With RULEBOOK_OLDER=<path to 0.2.3> the step back to an older version runs that one. Without, it is played.
import { spawn, execFileSync } from 'node:child_process'
import { createServer } from 'node:net'
import { createServer as web, request } from 'node:http'
import { copyFileSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const bin = process.argv[2] || 'target/debug/rulebook'
const dir = mkdtempSync(join(tmpdir(), 'rulebook-page-'))
// A home folder of its own, so that nothing depends on the Mac this runs on.
const env = { ...process.env, HOME: dir, RULEBOOK_DB: join(dir, 'rules.db') }
const kids = [], results = []
const line = (stream, re) => new Promise(done => { let s = ''; stream.on('data', d => { s += d; const m = s.match(re); if (m) done(m[1]) }) })
const finish = code => { kids.forEach(k => k.kill()); setTimeout(() => { try { rmSync(dir, { recursive: true, force: true }) } catch {} process.exit(code) }, 500) }
setTimeout(() => { console.log('TIMED OUT'); finish(1) }, 240000)
const check = (name, ok) => { results.push(ok); console.log(ok ? 'ok  ' : 'FAIL', name) }

for (const n of [1, 2]) execFileSync(bin, ['propose', '--statement', `Rule number ${n} says something`, '--prevents', 'a thing', '--stages', 'build', '--scope', 'everywhere', '--evidence', 'o/r#1 | it broke', '--evidence', 'o/r#2 | again'], { env })
const serve = async (port, program = bin) => { const s = spawn(program, ['serve', '--port', port], { env }); kids.push(s); return [s, await line(s.stdout, /127\.0\.0\.1:(\d+)/)] }
const stop = s => new Promise(r => { s.on('exit', r); s.kill() })
let [server, port] = await serve('0')
const chrome = spawn(process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', ['--headless=new', '--no-first-run', '--no-default-browser-check', '--use-mock-keychain', '--disable-sync', '--disable-component-update', '--disable-background-networking',
  '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost, EXCLUDE *.localhost', '--remote-debugging-port=0', `--user-data-dir=${dir}/chrome`, 'about:blank'])
kids.push(chrome)
const debug = await line(chrome.stderr, /127\.0\.0\.1:(\d+)/)
const tab = (await (await fetch(`http://127.0.0.1:${debug}/json`)).json()).find(t => t.type == 'page')
const ws = new WebSocket(tab.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r)
let id = 0; const waiting = {}
ws.onmessage = e => { const m = JSON.parse(e.data); waiting[m.id]?.(m.result) }
const send = (method, params = {}) => new Promise(r => { waiting[++id] = r; ws.send(JSON.stringify({ id, method, params })) })
const js = async x => (await send('Runtime.evaluate', { expression: x, returnByValue: true, awaitPromise: true })).result?.value
const sleep = ms => new Promise(r => setTimeout(r, ms))
const until = async (x, tries = 60) => { for (let i = 0; i < tries; i++) { if (await js(x)) return true; await sleep(50) } return false }
const go = async (url = `http://127.0.0.1:${port}/`) => {
  await send('Page.navigate', { url: 'about:blank' }); await send('Page.navigate', { url })
  return until(`document.querySelectorAll('article').length > 0`)
}
const press = key => js(`document.querySelector('[aria-label="Make active: ${key}"]').click()`)
const submit = () => js(`document.querySelector('form').requestSubmit()`)
const asked = `!!document.querySelector('input[type=password]')`
const said = `document.querySelector('main').textContent`

await send('Page.enable'); await go()
await press('R1')
check('without the link there is no form for a passphrase, and it says how to get the link', !(await js(asked)) && /one-time link.*In the Millryte menu, click Rulebook again/.test(await js(said)) && !(await js(`!!document.querySelector('form')`)))
await go(`http://127.0.0.1:${port}/#setup=${'0'.repeat(64)}`)
check('nor with a link somebody made up', await until(`/did not work/.test(${said})`) && !(await js(asked)))
await stop(server)
// In a terminal of its own, as a person runs it.
const terminal = spawn('script', ['-q', '/dev/null', bin, 'serve', '--port', port], { env, stdio: ['ignore', 'pipe', 'pipe'] }); kids.push(terminal)
const link = await line(terminal.stdout, /(http:\S+#setup=[0-9a-f]{64})/)
await go(link)
check('the link opens the form', await until(asked))
check('and is out of the address bar', await js(`location.href`) == `http://127.0.0.1:${port}/`)
const typePass = (a, b) => js(`document.querySelectorAll('input[type=password]').forEach((i, n) => i.value = n ? '${b}' : '${a}')`)
await typePass('short', 'short'); await submit()
check('a passphrase that is too short can be tried again', await until(`/10 characters/.test(document.querySelector('[role=alert]').textContent)`) && await js(asked))
await go(link)
check('the link works once', await until(`/did not work/.test(${said})`) && !(await js(asked)))
await stop(terminal)
const again = spawn('script', ['-q', '/dev/null', bin, 'serve', '--port', port], { env, stdio: ['ignore', 'pipe', 'pipe'] }); kids.push(again)
await go(await line(again.stdout, /(http:\S+#setup=[0-9a-f]{64})/)); await until(asked)
await typePass('a long passphrase', 'a long passphrase'); await submit()
check('and sets the passphrase, with nothing decided yet', await until(`/passphrase is set/.test(${said})`) && /0 active, 2 waiting.*Unlocked/.test(await js(`document.querySelector('#sum').textContent`)))
await stop(again); [server, port] = await serve(port)
await go(); await press('R1')
check('a decision asks for the passphrase', await until(asked))
await js(`document.querySelectorAll('input[type=password]').forEach(i => i.value = 'a long passphrase')`); await submit()
await until(`!${asked} && !!document.querySelector('form')`); await submit()
check('it says the rule is active', await until(`/R1 activated/.test(document.querySelector("#note").textContent)`))
check('the form closes and the rule leaves the list, with no refresh', await until(`!document.querySelector('form') && !document.querySelector('[aria-label$="R1"]')`))
check('the counts follow', /1 active, 1 waiting/.test(await js(`document.querySelector('#sum').textContent`)))
check('nothing is left in browser storage', (await js(`sessionStorage.length + localStorage.length`)) === 0)
await press('R2')
check('the next decision does not ask for the passphrase again', !(await js(asked)))
await js(`document.querySelector('form textarea').value = 'My own wording'; document.querySelectorAll('form textarea')[2].value = 'my reason'`)
const top = `document.querySelector('#sum').textContent`, own_words = `document.querySelector('form textarea').value`
// From here on: every text the top of the page shows, and a say over the answers it gets.
await js(`window.texts = []; new MutationObserver(() => { if (texts.at(-1) != ${top}) texts.push(${top}) }).observe(document.querySelector('#sum'), { childList: true, characterData: true, subtree: true })
  window.fail = 0; window.hold = false; window.older = false; window.real = fetch
  window.fetch = async (u, o) => { if (u != '/rules') return real(u, o); if (fail > 0) { fail--; throw Error('down') }
    const r = await real(u, o); if (hold) { hold = false; await new Promise(ok => window.release = ok) }
    if (older) { const d = await r.json(); delete d.unlocked; return Response.json(d) } return r }; 0`)
await js('fail = 1'); await until('fail == 0', 120); await sleep(4500)
check('one missed answer changes nothing at the top', await js(`texts.every(t => /Unlocked/.test(t))`))
await js('fail = 2')
check('two do: it says that it is not connected', await until(`/Not connected/.test(${top})`, 240))
check('and that goes again', await until(`/Unlocked/.test(${top})`, 120))
await stop(server); [server, port] = await serve(port)
check('after a restart the page says that it is locked', await until(`/[.] Locked/.test(${top})`, 180))
check('and keeps what was typed', await js(own_words) == 'My own wording')
await submit()
check('once locked it asks again, and says why', await until(asked) && /What you typed is kept/.test(await js(`document.querySelector('form').textContent`)))
check('and nothing was decided', /1 active, 1 waiting/.test(await js(`document.querySelector('#sum').textContent`)))
// An answer from before the page is unlocked, that arrives after it.
await js('hold = true'); await until('!!window.release', 120)
await js(`document.querySelector('input[type=password]').value = 'a long passphrase'`); await submit()
await until(`!${asked} && !!document.querySelector('form')`)
await js('release()'); await sleep(500)
check('a late answer from before does not lock the page', /Unlocked/.test(await js(top)))
check('what was typed comes back', await js(`[...document.querySelectorAll('form textarea')].map(t => t.value).filter((v, i) => i != 1).join('|')`) == 'My own wording|my reason')
await submit()
check('and that wording is what becomes active', await until(`/2 active, 0 waiting/.test(document.querySelector('#sum').textContent)`) && (await (await fetch(`http://127.0.0.1:${port}/rules`)).json()).rules.some(r => r.statement == 'My own wording' && r.state == 'active'))
await js('fail = 99'); await until(`/Not connected/.test(${top})`, 240)
await js(`document.querySelectorAll('nav button')[1].click()`)
check('a click while it is not connected does not bring the old label back', /Not connected/.test(await js(top)))
await js('fail = 0')
check('the next answer does', await until(`/Unlocked/.test(${top})`, 120))
// An older version is put back under an open form. It does not say whether the page is unlocked.
for (const n of [3, 4]) execFileSync(bin, ['propose', '--statement', `Rule number ${n} says something`, '--prevents', 'a thing', '--stages', 'build', '--scope', 'everywhere', '--evidence', 'o/r#1 | it broke', '--evidence', 'o/r#2 | again'], { env })
await js(`document.querySelectorAll('nav button')[0].click()`)
const unlock = async () => { await until(asked); await js(`document.querySelector('input[type=password]').value = 'a long passphrase'`); await submit(); return until(`!${asked} && !!document.querySelector('form textarea')`) }
for (const [key, at_once] of [['R3', false], ['R4', true]]) {
  const when = at_once ? 'sent at once' : 'sent later'
  await js('older = false'); await stop(server); [server, port] = await serve(port)
  await until(`/[.] Locked/.test(${top}) && !!document.querySelector('[aria-label="Make active: ${key}"]')`, 240)
  await press(key); await unlock(); await until(`/Unlocked/.test(${top})`)
  await js(`document.querySelector('form textarea').value = 'Typed for ${key}'`)
  await stop(server); await js(`older = ${!process.env.RULEBOOK_OLDER}`); [server, port] = await serve(port, process.env.RULEBOOK_OLDER || bin)
  if (!at_once) check('with an older version put back, the page is locked', await until(`/[.] Locked/.test(${top})`, 240))
  await submit()
  check(`it can be unlocked there, and the text comes back (${when})`, await unlock() && await js(own_words) == `Typed for ${key}`)
  await sleep(4500)
  check(`it stays unlocked (${when})`, /Unlocked/.test(await js(top)))
  await submit()
  check(`and the rule becomes active with that text (${when})`, await until(`/${key} activated/.test(${said})`) && (await (await fetch(`http://127.0.0.1:${port}/rules`)).json()).rules.some(r => r.statement == `Typed for ${key}` && r.state == 'active'))
}
await stop(server); [server, port] = await serve(port)
await go()
check('a refresh locks it', /[.] Locked/.test(await js(`document.querySelector('#sum').textContent`)))

// ---- the same page on a joined Mac. Between it and the rulebook stands what Millryte is there: it passes everything on,
// or gives an answer of its own, with its header.
let instead = {}, came = [], lost = null, arrives
const answer = (a, own) => own.cut ? a.destroy() : a.writeHead(own.code || 503, { 'Content-Type': 'text/plain; charset=utf-8', ...(own.word && { 'Millryte-Says': own.word }) }).end(own.text + '\n')
const between = web((q, a) => {
  if (q.method == 'POST') came.push(q.url)
  const own = instead[q.url]
  if (own) return q.resume().on('end', async () => { await own.wait; answer(a, own) })
  const at = `127.0.0.1:${port}`, headers = { ...q.headers, host: at, ...(q.headers.origin && { origin: `http://${at}` }) }
  q.pipe(request({ host: '127.0.0.1', port, path: q.url, method: q.method, headers }, r => {
    if (lost && q.url == '/decide') return r.resume() && loses(a, lost)
    a.writeHead(r.statusCode, r.headers); r.pipe(a)
  }).on('error', () => a.destroy()))
})
// The rulebook has answered, and the browser gets something else: `own`, half an answer, or none.
async function loses(a, { wait, own, half }) {
  await wait
  if (own) return answer(a, own)
  if (!half) return a.destroy()
  a.writeHead(200, { 'Content-Type': 'application/json', 'Content-Length': 999 }).write('{"message":'); setTimeout(() => a.destroy(), 100)
}
await new Promise(ok => between.listen(0, '127.0.0.1', ok))
const joined = `http://127.0.0.1:${between.address().port}/`
// A name can hold anything, so each has something that must not become HTML.
const answers = {
  unreachable: { text: 'Tower <i>cannot</i> be reached.' },
  not_done: { code: 502, text: 'The link to Tower <i>broke</i> before this arrived. Nothing was done.' },
  done: { code: 502, text: 'This was <i>done</i>. Load the page again.' },
  unknown: { code: 502, text: 'It is <i>not</i> known whether this was done. Load the page again and look.' },
  no_right: { code: 403, text: 'This Mac may <i>not</i> sign off. You can allow that in Millryte on Tower. Nothing was done.' },
  a_later_word: { code: 502, text: 'Something <i>else</i> happened.' },
}
for (const [word, a] of Object.entries(answers)) a.word = word
const is = (x, text) => `(${x}).trim() == ${JSON.stringify(text)}`
const twice = `missed = 0; tick().then(tick).then(() => ${top})`
const alert = `document.querySelector('[role=alert]').textContent`, box = `document.querySelector('form textarea').value`
const ready = `!document.querySelector('form [type=submit]').disabled`

await go(joined)
for (const a of Object.values(answers)) {
  instead = { '/rules': a }
  check(`${a.word}, for a read: one is not worth a word`, /4 active/.test(await js(`missed = 0; tick().then(() => ${top})`)))
  check(`${a.word}, for a read: the top is that sentence, as text`, await js(twice).then(t => t.trim() == a.text))
}
instead = { '/rules': { text: 'no word' } }
check('an answer without a word is shown as before', await js(twice) == 'Not connected. The rulebook is not running, or is being updated.')
instead = { '/rules': answers.unreachable }; await js(twice); instead = {}
check('and the page goes on asking', await until(`/4 active/.test(${top})`, 120))

await js(`document.querySelectorAll('nav button')[1].click()`); await js(`document.querySelector('[aria-label="Retire: R1"]').click()`)
for (const a of Object.values(answers)) {
  instead = { '/unlock': a }
  await js(`${alert.replace('.textContent', '')}.textContent = ''; document.querySelector('input[type=password]').value = 'a long passphrase'`); await submit()
  check(`${a.word}, for the passphrase: that sentence, and it stays typed`, await until(is(alert, a.text)) && await js(`document.querySelector('input[type=password]').value`) == 'a long passphrase')
}
instead = {}; await submit(); await until(`!${asked} && !!document.querySelector('form textarea')`)
const cancel = () => js(`[...document.querySelectorAll('form button')].find(b => b.textContent == 'Cancel').click()`)
for (const a of Object.values(answers)) {
  // A new form each time: one that had an unclear answer remembers it.
  await cancel(); await js(`document.querySelector('[aria-label="Retire: R1"]').click()`); await js(`${box} = 'my reason'`)
  instead = { '/decide': a }; came = []
  const was = await js('token')
  await submit()
  check(`${a.word}, for a decision: that sentence alone, beside the button`, await until(is(alert, a.text)) && !/nothing was saved/i.test(await js(said)) && await js(`!document.querySelector('[role=alert] i')`))
  await js(twice)
  check(`${a.word}: what was typed stays, the button works, and nothing is sent again`, await js(box) == 'my reason' && await js(ready) && came.filter(u => u == '/decide').length == 1)
  check(`${a.word}: the page stays unlocked`, !!was && await js('token') == was)
}
const recorded = 'The rulebook locked. Your first try was recorded. Unlock it and look.'
const first_try = 'The rulebook locked. It is not known whether your first try was recorded. Unlock it and look.'
// The rulebook was started again while the decision was under way, so the page is locked when the answer comes.
instead = { '/decide': { ...answers.unknown, wait: new Promise(ok => arrives = ok) } }
await js(`${alert.replace('.textContent', '')}.textContent = ''`); await submit(); await js(`token = ''`); arrives()
check('locked meanwhile: still only that sentence, and not that nothing was saved', await until(is(alert, answers.unknown.text)) && !(await js(asked)) && !/nothing was saved/i.test(await js(said)) && await js(box) == 'my reason')
instead = {}; await submit()
check('pressing again asks for the passphrase, and does not say that nothing was saved', await until(asked) && (await js(said)).includes(first_try) && !/nothing was saved/i.test(await js(said)))
check('and the text comes back', await until(asked) && await unlock() && await js(box) == 'my reason')
await submit()
check('and the decision is recorded', await until(`/R1 retired/.test(${said})`))
// The same with no answer at all, as it can happen on a Mac on its own: the rulebook records it, and the connection breaks.
const retired = async key => (await (await fetch(`http://127.0.0.1:${port}/rules`)).json()).rules.some(r => r.key == key && r.state == 'retired')
await js(`document.querySelector('[aria-label="Retire: R2"]').click()`); await until(`!!document.querySelector('form textarea')`)
await js(`${box} = 'my other reason'`)
lost = { wait: new Promise(ok => arrives = ok) }
await submit(); for (let i = 0; i < 60 && !(await retired('R2')); i++) await sleep(50)
await js(`token = ''`); arrives()
check('recorded, but the answer is lost and the page locked: it does not say that nothing was saved', await until(`${ready} || ${asked}`) && await retired('R2') && !/nothing was saved/i.test(await js(said)) && await js(box) == 'my other reason')
lost = null; await js('tick()')
check('and the next reading shows it at the top', /2 active, 0 waiting for you, 2 retired/.test(await js(top)))
// The first press was recorded, and nobody knows it. The page is locked by the time of the second one. "Edit" keeps the rule in the list.
const edits = async key => (await (await fetch(`http://127.0.0.1:${port}/rules`)).json()).rules.find(r => r.key == key).history.filter(h => h.kind == 'edited').length
const edit = async (key, text) => { await js(`document.querySelector('[aria-label="Edit: ${key}"]').click()`); if (await js(asked)) await unlock(); await js(`${box} = '${text}'`) }
for (const [name, own, half] of [['no answer'], ['half an answer', null, true], ['unknown', answers.unknown], ['done', answers.done], ['a later word', answers.a_later_word], ['502 without a word', { code: 502, text: 'It cannot be shown here.' }]]) {
  const had = await edits('R3'), text = `Edited, ${name}`
  await edit('R3', text)
  lost = { own, half }; await submit(); await until(`${ready} && ${alert} != ''`); lost = null
  check(`${name}: the first press was recorded`, await edits('R3') == had + 1)
  const says = name == 'done' ? recorded : first_try, other = name == 'done' ? first_try : recorded
  for (const time of ['', ', and locked once more']) {
    await js(`token = ''`); await submit()
    check(`${name}${time}: pressing again says what is known of the first press, and not that nothing was saved`, await until(asked) && (await js(said)).includes(says) && !(await js(said)).includes(other) && !/nothing was saved/i.test(await js(said)))
    check(`${name}${time}: the text comes back`, await unlock() && await js(box) == text)
  }
  await submit()
  check(`${name}: and it is not recorded twice`, await until(`/this rule changed while you were reading it/.test(${alert})`) && await edits('R3') == had + 1)
  await cancel()
}
// The last press without a normal answer is the one that counts.
const not_known = 'It is not known whether this was done. Load the page again and look.', was_done = 'This was done. Load the page again.'
for (const [one, two, says, beside] of [['done', 'unknown', first_try], ['unknown', 'done', recorded], ['done', 'not_done', recorded, was_done]]) {
  await edit('R4', 'Never sent')
  for (const word of [one, two]) { instead = { '/decide': answers[word] }; await submit(); await until(is(alert, word == two && beside || answers[word].text)) }
  instead = {}; await js(`token = ''`); await submit()
  check(`${one} and then ${two}: the right sentence`, await until(asked) && (await js(said)).includes(says))
  await unlock(); await cancel()
}
// Any other refusal of a later press must not hide it either.
const updating = { text: 'updating, try again in a moment' }, forbidden = { code: 403, text: 'use the page' }
for (const [name, first, says] of [['done', answers.done, was_done], ['unknown', answers.unknown, not_known], ['no answer', { cut: true }, not_known]]) {
  await edit('R4', 'Never sent')
  instead = { '/decide': first }; await submit(); await until(`${ready} && ${alert} != ''`)
  for (const later of [answers.unreachable, answers.not_done, answers.no_right, updating, forbidden]) {
    await js(`document.querySelector('[role=alert]').textContent = ''`)
    instead = { '/decide': later }; await submit()
    check(`${name}, and then ${later.word || later.text}: it still says what is known of the first press`, await until(`${ready} && ${is(alert, says)}`) && await js(box) == 'Never sent')
  }
  instead = {}; await cancel()
}
for (const a of [answers.unreachable, answers.not_done, answers.no_right]) {
  await edit('R4', 'Never sent')
  instead = { '/decide': a }; await submit(); await until(is(alert, a.text)); instead = {}
  await js(`token = ''`); await submit()
  check(`${a.word}, and then locked: nothing was saved, and it says so`, await until(asked) && (await js(said)).includes('The rulebook locked, so nothing was saved. What you typed is kept, and comes back when you unlock.') && await edits('R4') == 0)
  await unlock(); await cancel()
}
await edit('R4', 'Sent in the end')
instead = { '/decide': answers.unknown }; await submit(); await until(is(alert, answers.unknown.text)); instead = {}; await submit()
check('unknown, and then a press that goes through: shown as it is', await until(`/R4 edited/.test(${said}) && !document.querySelector('form')`) && await edits('R4') == 1 && !/not known/.test(await js(said)))

const noted = `document.querySelector('#note').textContent`
for (const a of Object.values(answers)) {
  instead = { '/setup': a }
  await go(`${joined}#setup=${'0'.repeat(64)}`)
  const known = ['unreachable', 'not_done'].includes(a.word)
  const text = known ? 'The set-up link did not work. Open the rulebook from the Millryte menu again.' : a.text
  check(`${a.word}, for the set-up link: ${known ? 'it did not work, and where to open the page' : 'that sentence alone'}`, await until(is(noted, text)))
}
instead = {}
await go(`${joined}#setup=${'0'.repeat(64)}`)
check('a link that the rulebook refuses is shown as before', await until(is(noted, 'The set-up link did not work: this link has been used, or is too old')))
// The answer comes some seconds later, when the page has read the rules already. Nobody has a passphrase there yet.
const used_port = port, empty = spawn(bin, ['serve', '--port', '0'], { env: { ...env, RULEBOOK_DB: join(dir, 'empty.db') } }); kids.push(empty)
port = await line(empty.stdout, /127\.0\.0\.1:(\d+)/)
for (const a of [answers.unreachable, answers.unknown]) {
  instead = { '/setup': { ...a, wait: new Promise(ok => arrives = ok) } }
  await send('Page.navigate', { url: 'about:blank' }); await send('Page.navigate', { url: `${joined}#setup=${'0'.repeat(64)}` })
  await until(`location.href == '${joined}' && document.readyState == 'complete'`); await js('tick()')
  const before = await js(`!!data && !data.passphrase_chosen && ${noted} == ''`)
  arrives()
  const text = a == answers.unreachable ? 'The set-up link did not work. Open the rulebook from the Millryte menu again.' : a.text
  check(`${a.word}, for the set-up link, late: the sentence still comes, and stays`, before && await until(is(noted, text)) && await js(`tick().then(() => ${is(noted, text)})`))
}
port = used_port; instead = {}; await stop(empty)
await send('Page.navigate', { url: 'about:blank' }); between.closeAllConnections(); between.close()

// ---- run by the app: it holds the port on both addresses, and hands it over as 3 and 4.
const hold = (host, p) => new Promise((ok, no) => { const s = createServer(); s.on('error', no); s.listen(p, host, () => ok(s)) })
const v4 = await hold('127.0.0.1', 0), p = v4.address().port, v6 = await hold('::1', p)
copyFileSync('tests/made-by-0.1.3.db', join(dir, 'app.db'))
const own = `http://rulebook.localhost:${p}`
const tool = spawn(bin, ['serve', '--from-app'], { env: { ...env, RULEBOOK_DB: join(dir, 'app.db') }, stdio: ['pipe', 'inherit', 'inherit', v4._handle.fd, v6._handle.fd] })
kids.push(tool); v4.close(); v6.close()
const tell = o => tool.stdin.write(JSON.stringify(o) + '\n')
tell({ agreement: 1, ports: [3, 4], address: own, hostname: null, changes: true, end_sign_ins: false })
const rules = async () => js(`fetch('/rules').then(r => r.json()).then(d => d.rules.map(r => r.state).join())`)
const health = () => js(`fetch('/health').then(r => r.json())`)
await go(`http://localhost:${p}/`)
check('plain localhost leads to its own address', await js(`location.href`) == own + '/')
await new Promise(r => setTimeout(r, 4500))
let h = await health()
check('a page left open is not use', h.last_use === null && h.unsent === false)
await js(`document.querySelectorAll('nav button')[1].click()`)
check('a click is', await until(`fetch('/health').then(r => r.json()).then(h => !!h.last_use && !h.unsent)`))
await js(`document.querySelectorAll('nav button')[0].click()`); await press('R3')
await js(`document.querySelector('input[type=password]').value = 'correct horse battery'`); await submit()
await until(`!${asked} && !!document.querySelector('form textarea')`)
// Move this page's clock on a minute instead of waiting for it.
await js(`told.at -= 60000; document.querySelector('form textarea').value = 'Typed while updating'; document.querySelector('form textarea').dispatchEvent(new Event('input', { bubbles: true }))`)
check('text that is not sent yet is reported', await until(`fetch('/health').then(r => r.json()).then(h => h.unsent)`))
tell({ changes: false }); await until(`fetch('/health').then(r => r.json()).then(h => !h.changes)`)
await submit()
check('during an update nothing is saved, and it says so', await until(`/updating, try again/.test(document.querySelector('[role=alert]').textContent)`) && await rules() == 'active,active,proposed')
check('what was typed is still there', await js(`document.querySelector('form textarea').value`) == 'Typed while updating' && (await health()).unsent)
tell({ changes: true }); await until(`fetch('/health').then(r => r.json()).then(h => h.changes)`)
await submit()
check('and is saved afterwards', await until(`/R3 activated/.test(${said})`) && await rules() == 'active,active,active')
check('then nothing is unsent', await until(`fetch('/health').then(r => r.json()).then(h => !h.unsent)`))
check('nothing is left in browser storage here either', (await js(`sessionStorage.length + localStorage.length`)) === 0)
// The same page as another Mac gets it from Millryte, which this plays with the header.
const laptop = sign_off => ({ format: 1, mac: '3b6a'.repeat(16), mac_name: 'Laptop', here: false, project: null, workspace: null, session: null, agent: null, sign_off, call: null, lost: [] })
const from = o => send('Network.setExtraHTTPHeaders', { headers: { 'Millryte-Caller': JSON.stringify(o) } })
const does = `document.querySelectorAll('article button').length`
await send('Network.enable'); await from(laptop(true)); await go(own + '/')
await js(`document.querySelectorAll('nav button')[1].click()`)
check('a Mac with the right has the buttons', await js(does) == 6 && !/may not decide/.test(await js(said)))
await js(`document.querySelector('[aria-label="Retire: R1"]').click()`)
await js(`document.querySelector('input[type=password]').value = 'correct horse battery'`); await submit()
await until(`!${asked} && !!document.querySelector('form textarea')`)
await js(`document.querySelector('form textarea').value = 'Typed on the laptop'`)
await from(laptop(false)); await submit()
check('the right is switched off under an open form: refused, it says why, and the text stays', await until(`/Laptop may not decide/.test(document.querySelector('[role=alert]').textContent)`) && await js(own_words) == 'Typed on the laptop' && await rules() == 'active,active,active')
await go(own + '/'); await js(`document.querySelectorAll('nav button')[1].click()`)
check('and then each rule says why, in place of its buttons', await js(does) == 0 && (await js(said)).split('Laptop may not decide about rules. You can allow that in Millryte on the Mac with the rulebook.').length == 4)
tool.stdin.end()
check('it ends with the app', await new Promise(r => tool.on('exit', c => r(c === 0))))

// ---- with many active rules: each is on the page, and one far down can be changed. On this Mac again.
await send('Network.setExtraHTTPHeaders', { headers: {} })
const many = { ...env, RULEBOOK_DB: join(dir, 'many.db') }, MANY = 60
for (let i = 1; i <= MANY; i++) execFileSync(bin, ['propose', '--statement', `Many, number ${i}.`, '--prevents', 'a thing', '--stages', 'build', '--scope', i % 2 ? 'everywhere' : 'bakery', '--evidence', 'o/r#1'], { env: many })
const full = spawn('script', ['-q', '/dev/null', bin, 'serve', '--port', '0'], { env: many, stdio: ['ignore', 'pipe', 'pipe'] }); kids.push(full)
const [, there, right] = (await line(full.stdout, /(http:\S+#setup=[0-9a-f]{64})/)).match(/^(.*)\/#setup=(.*)$/)
const tell_it = async (url, body) => (await fetch(there + url, { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: there }, body: JSON.stringify(body) })).json()
const pass = 'a long passphrase', { token } = await tell_it('/choose', { passphrase: pass, token: (await tell_it('/setup', { token: right })).token })
for (const r of (await (await fetch(`${there}/rules`)).json()).rules) await tell_it('/decide', { token, id: r.id, seen: r.last_event, action: 'activate', why: '', statement: r.statement, prevents: r.prevents, stages: r.stages, scope: r.scope })
await go(`${there}/`).catch(() => {}); await until(`/${MANY} active/.test(${top})`)
await js(`document.querySelectorAll('nav button')[1].click()`)
const cards = `[...document.querySelectorAll('article')].filter(a => a.offsetHeight > 0).map(a => a.querySelector('h2').textContent)`
check(`with ${MANY} active rules, each one is on the page`, JSON.stringify(await js(cards)) == JSON.stringify(Array.from({ length: MANY }, (_, i) => `Many, number ${i + 1}.`)))
check('and the search of the browser finds the last one', await js(`window.find('Many, number ${MANY}.')`))
await js(`document.querySelector('nav select').value = 'bakery'; document.querySelector('nav select').onchange()`)
check('and those of one project alone', await js(`document.querySelectorAll('article').length`) == MANY / 2)
await js(`document.querySelector('[aria-label="Edit: R${MANY}"]').click()`); await unlock()
check('the form of the last one opens in view', await js(`(r => r.top >= 0 && r.bottom <= innerHeight)(document.activeElement.getBoundingClientRect()) && document.activeElement.tagName == 'TEXTAREA'`))
await js(`${box} = 'Many, changed.'`); await submit()
check('and is saved', await until(`/R${MANY} edited/.test(${said})`) && (await js(cards)).at(-1) == 'Many, changed.')
// ---- an entry that the user did not sign: what the warning says for one rule, and for several
const forge = rule => execFileSync('sqlite3', [many.RULEBOOK_DB, `INSERT INTO events (rule_id,at,by_whom,kind,data) VALUES (${rule},datetime('now'),'the user','retired','{"why":"x"}')`])
check('with nothing unsigned there is no warning', !/signature/.test(await js(noted)))
forge(1); await go(`${there}/`)
check('one unsigned rule is named, with each cause and what to do', await until(`/^R1: .*written or changed it, or changed or removed an earlier decision, perhaps about another rule.*can also be a decision of your own.*check that your rules are as you want them. If not, decide again/.test(${noted})`))
forge(2); await go(`${there}/`)
check('and several', await until(`/^R1, R2: the history/.test(${noted})`))
full.kill()
finish(results.every(Boolean) ? 0 : 1)
