// Real MCP client (official SDK) against a running Orbit. usage: node e2e.mjs <orbit exe> <project dir>
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';
import fs from 'node:fs'; import path from 'node:path'; import os from 'node:os'; import http from 'node:http';
const [exe, dir] = process.argv.slice(2);
const win = process.platform === 'win32';
let fails = 0;
const ok = (name, cond, extra) => { if (!cond) fails++; console.log((cond ? 'ok   ' : 'FAIL ') + name + (cond ? '' : '  ' + JSON.stringify(extra)?.slice(0, 900))); };
const connect = async (...extra) => { const c = new Client({ name: 'e2e', version: '1' }); await c.connect(new StdioClientTransport({ command: exe, args: ['mcp', ...extra], env: process.env })); return c; };
const c = await connect();
const raw = async (cl, name, args = {}) => { const r = await cl.callTool({ name, arguments: args }, undefined, { timeout: 120000 }); const t = r.content[0].text; let v = t; try { v = JSON.parse(t); } catch { const i = t.indexOf('\n\n'); try { v = { ...JSON.parse(i < 0 ? t : t.slice(0, i)), text: i < 0 ? '' : t.slice(i + 2) }; } catch { v = { text: t }; } } v.isError = !!r.isError; v.raw = t; return v; };
const call = (n, a) => raw(c, n, a);
const t0 = Date.now(); const step = async (name, f) => { const s = Date.now(); try { await f(); } catch (e) { fails++; console.log('FAIL ' + name + ' threw ' + e); } if (Date.now() - s > 3000) console.log(`     (${name}: ${Date.now() - s} ms)`); };

const tools = (await c.listTools()).tools; ok('listTools', tools.length >= 40, tools.length);
const st = await call('app_status'); ok('app_status', st.access === 'full' && st.app === 'Orbit', st);
let g, t, g2;
await step('groups', async () => {
  let r = await call('create_group', { path: dir, name: 'E2E' }); g = r.group?.id; ok('create_group keeps screen', g && r.group.on_screen === false, r);
  r = await call('rename_group', { group: g, name: 'E2E dois' }); ok('rename_group', r.name === 'E2E dois', r);
  r = await call('move_group', { group: 'e2e DOIS', position: 1 }); ok('move_group by name', r.order?.[0] === 'E2E dois', r);
  r = await call('create_group', { path: '/nao/existe' }); ok('create_group bad path', r.isError, r);
});
await step('terminal', async () => {
  let r = await call('create_terminal', { group: g, title: 'testes', command: win ? 'Write-Output "ola ção"' : 'echo "ola ção"' }); t = r.terminal;
  ok('create_terminal + command', r.command_result?.exit_code === 0 && r.command_result.output.includes('ola ção'), r);
  r = await call('run_command', { terminal: t, command: win ? 'cmd /c exit 3' : 'bash -c "exit 3"' }); ok('exit code', r.exit_code === 3 && r.status === 'failed', r);
  const s = Date.now(); r = await call('run_command', { terminal: t, command: win ? 'Start-Sleep 2; echo fim' : 'sleep 2; echo fim' }); ok('waits for end', r.status === 'succeeded' && /fim/.test(r.raw) && Date.now() - s < 4500, [r, Date.now() - s]);
  r = await call('run_command', { terminal: t, command: win ? 'Start-Sleep 5; echo tarde' : 'sleep 5; echo tarde', timeout_seconds: 1 }); ok('timeout says running', r.status === 'running', r);
  let b = await call('run_command', { terminal: t, command: 'echo x' }); ok('busy refused', b.isError && /busy/.test(b.raw), b);
  b = await call('close_terminal', { terminal: t }); ok('close busy refused', b.isError, b);
  r = await call('wait_for', { terminal: t, until: 'command_end', timeout_seconds: 20 }); ok('wait_for command_end', r.met === true && /tarde/.test(r.raw), r);
  r = await call('run_command', { terminal: t, command: 'a\nb' }); ok('multi-line refused', r.isError, r);
  r = await call('list_commands', { terminal: t }); ok('list_commands', r.commands?.length >= 4, r);
  r = await call('read_command', { terminal: t, command_id: r.commands?.at(-1)?.command_id }); ok('read_command', /ola/.test(r.raw), r);
  r = await call('run_command', { terminal: t, command: win ? '1..3000 | % { "linha $_" }' : 'seq -f "linha %g" 1 3000', max_chars: 500 }); ok('long output keeps the end', r.truncated === true && /linha 3000/.test(r.raw) && r.raw.length < 1400, r);
});
await step('input', async () => {
  let r = await call('send_input', { terminal: t, text: 'echo digitado', enter: true }); ok('send_input', r.sent, r);
  r = await call('wait_for', { terminal: t, until: 'text', text: 'digitado', timeout_seconds: 10 }); ok('wait_for text', r.met === true, r);
  await new Promise(r => setTimeout(r, 1000)); await call('wait_for', { terminal: t, until: 'command_end', timeout_seconds: 10 });
  r = await call('run_command', { terminal: t, command: win ? '$x = Read-Host "Continue? [y/N]"; echo "resp $x"' : 'read -p "Continue? [y/N] " x; echo "resp $x"', timeout_seconds: 20 }); ok('question reported', r.status === 'waiting_for_input' || r.status === 'running', r); console.log('     question status:', r.status, r.asks_for);
  await call('send_input', { terminal: t, text: 'y', enter: true }); r = await call('wait_for', { terminal: t, until: 'command_end', timeout_seconds: 10 }); ok('answered question', /resp y/.test(r.raw), r);
  if (!win) {
    r = await call('run_command', { terminal: t, command: 'read -s -p "Password: " p; echo "len ${#p}"', timeout_seconds: 20 }); ok('password prompt stops', r.status === 'waiting_for_input' && r.asks_for === 'password', r);
    r = await call('send_input', { terminal: t, text: 'abc', enter: true }); ok('password typing refused', r.isError && /password/.test(r.raw), r);
    r = await call('send_input', { terminal: t, keys: ['ctrl+c'] }); ok('ctrl+c cancels password prompt', r.sent === true, r);
    await new Promise(r => setTimeout(r, 1500));
  }
  r = await call('run_command', { terminal: t, command: win ? 'ping -n 60 127.0.0.1' : 'sleep 60', timeout_seconds: 1 }); r = await call('send_input', { terminal: t, keys: ['ctrl+c'] }); r = await call('wait_for', { terminal: t, until: 'command_end', timeout_seconds: 10 }); ok('ctrl+c stops', r.met === true, r);
});
await step('layout', async () => {
  let a = (await call('create_terminal', { group: g, beside: t, direction: 'down' })).terminal; let b = (await call('create_terminal', { group: g, title: 'solto' })).terminal;
  let l = await call('list_groups', { group: g }); let tabs = l.groups[0].tabs; ok('split beside', tabs.some(x => x.terminals?.length === 2), tabs);
  let r = await call('arrange_terminals', { terminals: [t, a, b], layout: 'grid', title: 'grade' }); ok('grid', r.group?.tabs.some(x => x.terminals?.length === 3 && x.title === 'grade'), r);
  r = await call('arrange_terminals', { terminals: [t, a, b], layout: 'tabs' }); ok('back to tabs', r.group?.tabs.filter(x => x.terminals).every(x => x.terminals.length === 1), r);
  r = await call('rename_terminal', { terminal: b, title: 'novo nome' }); ok('rename_terminal', r.title === 'novo nome', r);
  g2 = (await call('create_group', { path: dir, name: 'Outro' })).group.id;
  r = await call('move_terminal', { terminal: b, group: 'Outro' }); ok('move across groups keeps title', r.group?.name === 'Outro' && r.group.tabs.some(x => x.title === 'novo nome'), r);
  r = await call('run_command', { terminal: b, command: 'echo vivo' }); ok('moved terminal alive', /vivo/.test(r.raw) && r.exit_code === 0, r);
  r = await call('move_terminal', { terminal: b, position: 1 }); ok('move position', r.group?.tabs[0].title === 'novo nome', r);
  r = await call('focus', { terminal: b, raise: true }); ok('focus', r.group?.name === 'Outro' && r.terminal === b, r);
  r = await call('close_terminal', { terminal: a }); ok('close_terminal', !r.isError, r);
  r = await call('close_group', { group: 'Outro' }); ok('close_group', !r.isError && r.closed === 'Outro', r);
  r = await call('read_terminal', { terminal: b }); ok('closed terminal is gone', r.isError, r);
});
await step('files git', async () => {
  let r = await call('list_files', { group: g }); ok('list_files', JSON.stringify(r).includes('a.txt'), r);
  r = await call('read_file', { group: g, path: 'a.txt' }); ok('read_file', /primeira/.test(r.raw), r);
  r = await call('read_file', { group: g, path: '../../../etc/passwd' }); ok('read outside refused', r.isError, r);
  fs.appendFileSync(path.join(dir, 'a.txt'), 'nova linha\n'); fs.writeFileSync(path.join(dir, 'b.txt'), 'arquivo novo\n');
  r = await call('git_status', { group: g }); ok('git_status', /b\.txt/.test(r.raw) && /a\.txt/.test(r.raw), r);
  r = await call('git_diff', { group: g, path: 'a.txt' }); ok('git_diff', /\+nova linha/.test(r.raw), r);
  r = await call('git_diff', { group: g, path: 'b.txt' }); ok('git_diff untracked', /\+arquivo novo/.test(r.raw), r);
  r = await call('git_stage', { group: g, path: 'a.txt' }); ok('git_stage', !r.isError, r);
  r = await call('git_commit', { group: g, message: 'pela API' }); ok('git_commit', !r.isError, r);
  r = await call('git_log', { group: g, limit: 5 }); ok('git_log', /pela API/.test(r.raw) && !/"lane"/.test(r.raw), r);
  const oid = r.commits?.[0]?.oid || r.commits?.[0]?.hash; const sh = await call('git_show', { group: g, commit: oid }); ok('git_show', /a\.txt/.test(sh.raw), [oid, sh, r.commits?.[0]]);
  r = await call('git_branches', { group: g }); ok('git_branches', !r.isError, r);
  fs.writeFileSync(path.join(dir, 'c.env'), 'AWS_ACCESS_KEY_ID=AKIA' + 'QWERTYUIOPASDFGH\nTOKEN=ghp_' + 'a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8\n'); await call('git_stage', { group: g, path: 'c.env' });
  r = await call('git_commit', { group: g, message: 'x' }); ok('commit with secret refused', r.isError && /possible_secret/.test(r.raw), r);
  r = await call('run_command', { terminal: t, command: win ? 'type c.env' : 'cat c.env' }); ok('token masked in output', /••••/.test(r.raw) && !/a1B2c3D4e5F6/.test(r.raw), r);
  r = await call('search', { group: g, query: 'primeira' }); ok('search files', r.files?.length > 0, r);
  r = await call('open_file', { group: g, path: 'a.txt', line: 2 }); ok('open_file', r.opened === 'a.txt', r);
  r = await call('list_notes', {}); console.log('     list_notes:', r.raw.slice(0, 160));
});
await step('app', async () => {
  let r = await call('list_app_commands', { query: 'tema' }); ok('list_app_commands', r.commands?.length > 0, r);
  const all = await call('list_app_commands'); ok('no personal commands', !/ShareTabByLink|ToggleHideSecrets/.test(all.raw), all); console.log('     commands', all.commands?.length);
  r = await call('run_app_command', { id: 'ShareTabByLink' }); ok('personal refused', r.isError, r);
  r = await call('run_app_command', { id: 'ToggleNotes' }); ok('run_app_command', !r.isError, r); await call('run_app_command', { id: 'ToggleNotes' });
  r = await call('list_agents'); ok('list_agents', Array.isArray(r.installed), r); console.log('     agents', r.installed?.map(a => a.id).join());
  r = await call('agent_usage'); ok('agent_usage', !r.isError, r);
  r = await call('orchestrator_status'); ok('orchestrator_status', r.phase !== undefined, r);
  r = await call('open_url', { url: 'file:///etc/passwd' }); ok('open_url file refused', r.isError, r);
  r = await call('notify', { message: 'teste' }); ok('notify', !r.isError, r);
  r = await call('nao_existe').catch(e => ({ isError: true, raw: String(e) })); ok('unknown tool', r.isError, r);
});
await step('read only', async () => {
  const ro = await connect('--read-only'); const names = (await ro.listTools()).tools.map(x => x.name); ok('read-only hides writes', names.includes('read_terminal') && !names.includes('run_command'), names);
  let r = await raw(ro, 'run_command', { terminal: t, command: 'echo nao' }).catch(e => ({ isError: true, raw: String(e) })); ok('read-only refuses writes', r.isError, r);
  r = await raw(ro, 'list_groups'); ok('read-only reads', r.groups?.length > 0, r); await ro.close();
});
await step('strangers', async () => {
  const cfg = process.env.ORBIT_CONFIG_DIR; const info = JSON.parse(fs.readFileSync(path.join(cfg, 'api.json')));
  const post = (h) => new Promise(res => { const q = http.request({ host: '127.0.0.1', port: info.port, path: '/v1/call', method: 'POST', headers: { 'content-type': 'application/json', ...h } }, m => { m.resume(); res(m.statusCode); }); q.on('error', () => res(0)); q.end('{"tool":"list_groups"}'); });
  ok('no token', await post({}) === 401); ok('wrong token', await post({ authorization: 'Bearer x' }) === 401);
  ok('browser origin', await post({ authorization: 'Bearer ' + info.token, origin: 'https://evil.example' }) === 403); ok('rebinding host', await post({ authorization: 'Bearer ' + info.token, host: 'evil.example' }) === 403);
  ok('good token', await post({ authorization: 'Bearer ' + info.token }) === 200);
  if (!win) ok('api.json 0600', (fs.statSync(path.join(cfg, 'api.json')).mode & 0o777) === 0o600);
});
await step('parallel', async () => {
  const ts = await Promise.all([1, 2, 3].map(i => call('create_terminal', { group: g, command: win ? `Start-Sleep 1; echo par${i}` : `sleep 1; echo par${i}`, timeout_seconds: 25 })));
  ok('parallel terminals', ts.every((x, i) => x.command_result?.output?.includes('par' + (i + 1))), ts);
});
await c.close(); console.log(fails ? `\n${fails} FAILED` : '\nALL OK', `${Date.now() - t0} ms`); process.exit(fails ? 1 : 0);
