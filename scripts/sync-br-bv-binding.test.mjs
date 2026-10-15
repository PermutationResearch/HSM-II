import assert from 'node:assert/strict'
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import test from 'node:test'
import * as sync from './sync-br-bv-company-os.mjs'

const companyId = '11111111-1111-4111-8111-111111111111'
const oldToken = 'hsmp_old_fixture'
const selectedToken = 'hsmp_selected_fixture'
const bearer = 'fixture_bearer'

function fixture(t) {
  const workspace = mkdtempSync(resolve(tmpdir(), 'beads-binding-'))
  t.after(() => rmSync(workspace, { recursive: true, force: true }))
  const binding = resolve(workspace, 'binding.env')
  const contents = `# preserve comments\r\nHSM_COMPANY_ID=${companyId}\r\nHSM_PRINCIPAL_TOKEN=${oldToken} # keep token comment\r\nHSM_BEADS_OUTBOX_EXECUTOR_TOKEN=executor_original\r\nHSM_FLYWHEEL_AGENT_REF=original-agent\r\nCUSTOM_URL=https://example.test/path?a=1#tail\r\nCUSTOM_QUOTED="some value"\r\n`
  writeFileSync(binding, contents, { mode: 0o600 })
  return { workspace, binding, contents }
}

function input(f, fetchImpl, mode = 'check') {
  return { mode, selectedBindingPath: f.binding, expectedWorkspace: f.workspace,
    selectedCompanyId: companyId, selectedPrincipalToken: selectedToken,
    selectedTransportBearer: bearer, apiBase: 'http://fixture.invalid', fetchImpl }
}

function responses(f, options = {}) {
  const calls = []
  const fetchImpl = async (url, init) => {
    calls.push({ url, init })
    assert.equal(init.method, 'GET', 'Binding maintenance must never send mutations')
    assert.equal(init.redirect, 'error', 'Credential-bearing requests must reject redirects')
    assert.equal(init.headers.authorization, `Bearer ${bearer}`)
    if (url.endsWith('/health')) {
      assert.equal(init.headers['x-hsm-principal-token'], undefined)
      assert.equal(init.headers['x-hsm-principal-company-id'], undefined)
      return Response.json({ ok: true }, { status: options.healthStatus ?? 200 })
    }
    assert.equal(init.headers['x-hsm-principal-token'], selectedToken)
    assert.equal(init.headers['x-hsm-principal-company-id'], companyId)
    if (url.endsWith('/principal-session')) return Response.json(
      { ok: true, company_id: options.sessionCompany ?? companyId, principal: 'owner', private: selectedToken },
      { status: options.principalStatus ?? 200 },
    )
    options.beforeCompanyReply?.()
    return Response.json({ company: { id: options.company ?? companyId, hsmii_home: options.workspace ?? f.workspace } })
  }
  return { calls, fetchImpl }
}

test('documented CLI performs only authenticated reads and keeps check mode byte-for-byte unchanged', async t => {
  const f = fixture(t), paths = []
  const server = createServer((request, response) => {
    paths.push({ path: request.url, method: request.method })
    assert.equal(request.headers.authorization, `Bearer ${bearer}`)
    response.setHeader('content-type', 'application/json')
    response.end(JSON.stringify(request.url.endsWith('/health') ? { ok: true }
      : request.url.endsWith('/principal-session') ? { ok: true, company_id: companyId, principal: 'owner' }
        : { company: { id: companyId, hsmii_home: f.workspace } }))
  })
  await new Promise(resolveListen => server.listen(0, '127.0.0.1', resolveListen))
  try {
    const child = spawn(process.execPath, [resolve(import.meta.dirname, 'sync-br-bv-company-os.mjs'), '--check-binding'], {
      env: { ...process.env, HOME: f.workspace, HSM_COMPANY_OS_AUTH_HOME: f.workspace, HSMII_HOME: f.workspace, HSM_BR_BV_BINDING_FILE: f.binding, HSM_COMPANY_OS_WORKSPACE_ROOT: f.workspace,
        HSM_COMPANY_ID: companyId, HSM_PRINCIPAL_TOKEN: selectedToken, HSM_COMPANY_API_BEARER_TOKEN: bearer,
        HSM_CONSOLE_URL: `http://127.0.0.1:${server.address().port}` },
      stdio: ['ignore', 'pipe', 'pipe'],
    })
    let stdout = '', stderr = ''
    child.stdout.on('data', chunk => { stdout += chunk })
    child.stderr.on('data', chunk => { stderr += chunk })
    const [code] = await once(child, 'exit')
    assert.equal(code, 0, stderr)
    assert.equal(JSON.parse(stdout).status, 'verified')
    assert.equal(paths.length, 3)
    assert.ok(paths.every(row => row.method === 'GET'))
    assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
    assert.equal(existsSync(`${f.binding}.sync.lock`), false)
    assert.ok(!stdout.includes(selectedToken) && !stderr.includes(selectedToken))
  } finally { await new Promise(resolveClose => server.close(resolveClose)) }
})

test('local refresh preserves arbitrary fields, company, executor, CRLF and private mode', async t => {
  const f = fixture(t), remote = responses(f)
  const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
  assert.equal(result.status, 'verified')
  assert.equal(result.refreshed, true)
  assert.equal(readFileSync(f.binding, 'utf8'), f.contents.replace(oldToken, selectedToken))
  assert.equal(statSync(f.binding).mode & 0o777, 0o600)
  assert.equal(existsSync(`${f.binding}.sync.lock`), false)
  assert.equal(remote.calls.length, 3)
  assert.ok(!JSON.stringify(result).includes(selectedToken))
})

test('rejected principal is distinct from accepted transport and refuses refresh without leaking body', async t => {
  const f = fixture(t), remote = responses(f, { principalStatus: 401 })
  const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
  assert.equal(result.transport, 'verified')
  assert.equal(result.status, 'failed')
  assert.equal(result.check, 'principal')
  assert.equal(result.http_status, 401)
  assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
  assert.equal(remote.calls.length, 2)
  assert.ok(!JSON.stringify(result).includes(selectedToken))
})

test('transport-only health remains verified when principal middleware rejects the selected token', async t => {
  const f = fixture(t), calls = []
  const fetchImpl = async (url, init) => {
    calls.push({ url, headers: init.headers })
    if (url.endsWith('/health')) {
      return Response.json({ ok: true }, { status: init.headers['x-hsm-principal-token'] ? 401 : 200 })
    }
    return Response.json({ error: 'principal rejected' }, { status: 401 })
  }
  const result = await sync.checkOrRefreshBinding(input(f, fetchImpl, 'refresh'))
  assert.equal(result.transport, 'verified', 'A rejected principal must not mask accepted transport health')
  assert.equal(result.check, 'principal')
  assert.equal(result.http_status, 401)
  assert.equal(calls.length, 2)
  assert.equal(calls[0].headers.authorization, `Bearer ${bearer}`)
  assert.equal(calls[0].headers['x-hsm-principal-token'], undefined)
  assert.equal(calls[0].headers['x-hsm-principal-company-id'], undefined)
  assert.equal(calls[1].headers['x-hsm-principal-token'], selectedToken)
  assert.equal(calls[1].headers['x-hsm-principal-company-id'], companyId)
  assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
})

test('rejected transport stops before principal validation and preserves the binding', async t => {
  const f = fixture(t), remote = responses(f, { healthStatus: 401 })
  const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
  assert.equal(result.status, 'failed')
  assert.equal(result.check, 'transport')
  assert.equal(result.http_status, 401)
  assert.equal(result.principal, 'unverified')
  assert.equal(remote.calls.length, 1)
  assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
})

test('actual credential-bearing fetch refuses redirects without contacting their target', async t => {
  const f = fixture(t), paths = []
  const server = createServer((request, response) => {
    paths.push(request.url)
    response.writeHead(302, { location: `/forbidden/${selectedToken}` })
    response.end(selectedToken)
  })
  await new Promise(resolveListen => server.listen(0, '127.0.0.1', resolveListen))
  try {
    const result = await sync.checkOrRefreshBinding({ ...input(f, fetch, 'refresh'),
      apiBase: `http://127.0.0.1:${server.address().port}` })
    assert.equal(result.status, 'failed')
    assert.equal(result.check, 'transport')
    assert.equal(result.code, 'request_unavailable')
    assert.deepEqual(paths, ['/api/company/health'])
    assert.ok(!JSON.stringify(result).includes(selectedToken))
    assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
  } finally { await new Promise(resolveClose => server.close(resolveClose)) }
})

test('wrong selected company, session company or workspace cannot refresh local authority', async t => {
  for (const options of [{ sessionCompany: 'other' }, { company: 'other' }, { workspace: '/other' }]) {
    const f = fixture(t), remote = responses(f, options)
    const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
    assert.equal(result.status, 'failed')
    assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
  }
  const f = fixture(t), remote = responses(f)
  const result = await sync.checkOrRefreshBinding({ ...input(f, remote.fetchImpl, 'refresh'), selectedCompanyId: '22222222-2222-4222-8222-222222222222' })
  assert.equal(result.status, 'failed')
  assert.equal(remote.calls.length, 0)
  assert.equal(readFileSync(f.binding, 'utf8'), f.contents)
})

test('refresh refuses concurrent binding edits and preserves the other writer', async t => {
  const f = fixture(t), concurrent = `${f.contents}OTHER_WRITER=saved\r\n`
  const remote = responses(f, { beforeCompanyReply: () => writeFileSync(f.binding, concurrent) })
  const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
  assert.equal(result.status, 'failed')
  assert.equal(result.code, 'binding_changed')
  assert.equal(readFileSync(f.binding, 'utf8'), concurrent)
})

test('unsafe or symlinked bindings are rejected before credential-bearing fetch', async t => {
  for (const kind of ['symlink', 'public', 'quoted', 'duplicate']) {
    const f = fixture(t), remote = responses(f)
    if (kind === 'public') chmodSync(f.binding, 0o644)
    else if (kind === 'quoted') writeFileSync(f.binding, f.contents.replace(oldToken, `"${oldToken}"`))
    else if (kind === 'duplicate') writeFileSync(f.binding, `${f.contents}HSM_COMPANY_ID=${companyId}\r\n`)
    else {
      const original = `${f.binding}.original`
      writeFileSync(original, f.contents, { mode: 0o600 })
      rmSync(f.binding)
      symlinkSync(original, f.binding)
    }
    const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
    assert.equal(result.status, 'failed')
    assert.equal(remote.calls.length, 0)
  }
})

test('existing synchronization owner prevents refresh before any remote request', async t => {
  const f = fixture(t), remote = responses(f)
  writeFileSync(`${f.binding}.sync.lock`, `${process.pid}\n`, { mode: 0o600 })
  const result = await sync.checkOrRefreshBinding(input(f, remote.fetchImpl, 'refresh'))
  assert.equal(result.status, 'failed')
  assert.equal(result.code, 'binding_locked')
  assert.equal(remote.calls.length, 0)
  assert.equal(readFileSync(`${f.binding}.sync.lock`, 'utf8'), `${process.pid}\n`)
})


test('documented refresh CLI preserves local authority unless the selected principal passes', async t => {
  for (const principalStatus of [200, 401]) {
    const f = fixture(t), requests = []
    const server = createServer((request, response) => {
      requests.push({ path: request.url, method: request.method, headers: request.headers })
      response.setHeader('content-type', 'application/json')
      const principal = request.url.endsWith('/principal-session')
      response.statusCode = principal ? principalStatus : 200
      response.end(JSON.stringify(request.url.endsWith('/health') ? { ok: true }
        : principal ? principalStatus === 200 ? { ok: true, company_id: companyId, principal: 'owner' }
          : { error: selectedToken }
          : { company: { id: companyId, hsmii_home: f.workspace } }))
    })
    await new Promise(resolveListen => server.listen(0, '127.0.0.1', resolveListen))
    try {
      const child = spawn(process.execPath, [resolve(import.meta.dirname, 'sync-br-bv-company-os.mjs'), '--refresh-binding'], {
        env: { ...process.env, HOME: f.workspace, HSM_COMPANY_OS_AUTH_HOME: f.workspace, HSMII_HOME: f.workspace,
          HSM_BR_BV_BINDING_FILE: f.binding, HSM_COMPANY_OS_WORKSPACE_ROOT: f.workspace,
          HSM_COMPANY_ID: companyId, HSM_PRINCIPAL_TOKEN: selectedToken,
          HSM_COMPANY_API_BEARER_TOKEN: bearer, HSM_CONSOLE_URL: `http://127.0.0.1:${server.address().port}` },
        stdio: ['ignore', 'pipe', 'pipe'],
      })
      let stdout = '', stderr = ''
      child.stdout.on('data', chunk => { stdout += chunk })
      child.stderr.on('data', chunk => { stderr += chunk })
      const [code] = await once(child, 'exit')
      const result = JSON.parse(stdout)
      assert.equal(code, principalStatus === 200 ? 0 : 1, stderr)
      assert.equal(result.status, principalStatus === 200 ? 'verified' : 'failed')
      assert.equal(result.refreshed, principalStatus === 200)
      assert.equal(result.transport, 'verified')
      if (principalStatus === 401) assert.equal(result.check, 'principal')
      assert.ok(requests.every(request => request.method === 'GET'))
      assert.equal(requests[0].headers['x-hsm-principal-token'], undefined)
      assert.equal(requests[1].headers['x-hsm-principal-token'], selectedToken)
      assert.equal(readFileSync(f.binding, 'utf8'), principalStatus === 200 ? f.contents.replace(oldToken, selectedToken) : f.contents)
      assert.equal(existsSync(`${f.binding}.sync.lock`), false)
      assert.ok(!stdout.includes(selectedToken) && !stderr.includes(selectedToken))
    } finally { await new Promise(resolveClose => server.close(resolveClose)) }
  }
})
