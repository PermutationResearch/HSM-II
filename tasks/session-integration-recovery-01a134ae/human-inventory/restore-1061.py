from pathlib import Path
p=Path('/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/human-inventory/fixture/scripts/company-os-mutation-auth-inventory.mjs');s=p.read_text();a=s.index('function protectedHumanExecutionProven() {');b=s.index('  const privileges = ',a)
block=r'''function sqlPrivilegeCode(source) {
  const chunks = []
  let cursor = 0
  const blank = (start, end) => {
    chunks.push(source.slice(cursor, start), source.slice(start, end).replace(/[^\n]/g, ' '))
    cursor = end
  }
  for (let index = 0; index < source.length; index += 1) {
    if (source.startsWith('--', index)) {
      const next = source.indexOf('\n', index)
      const end = next < 0 ? source.length : next
      blank(index, end); index = end - 1
    } else if (source.startsWith('/*', index)) {
      let depth = 1, end = index + 2
      while (end < source.length && depth > 0) {
        if (source.startsWith('/*', end)) { depth += 1; end += 2 }
        else if (source.startsWith('*/', end)) { depth -= 1; end += 2 }
        else end += 1
      }
      blank(index, end); index = end - 1
    } else if (source[index] === "'") {
      const escaped = index > 0 && /[eE]/.test(source[index - 1])
        && (index < 2 || !/[A-Za-z0-9_]/.test(source[index - 2]))
      let end = index + 1
      while (end < source.length) {
        if (escaped && source[end] === '\\') end += 2
        else if (source[end] === "'" && source[end + 1] === "'") end += 2
        else if (source[end++] === "'") break
      }
      blank(index, end); index = end - 1
    } else if (source[index] === '"') {
      let end = index + 1
      while (end < source.length) {
        if (source[end] === '"' && source[end + 1] === '"') end += 2
        else if (source[end++] === '"') break
      }
      index = end - 1
    }
  }
  return chunks.join('') + source.slice(cursor)
}
function protectedHumanExecutionProven() {
  // Ignore examples in SQL literals/comments when inspecting effective GRANTs.
  const code = sqlPrivilegeCode(issuerMigrationSql)
  const signature = String.raw`public\.company_human_decider_authority_lock\s*\(\s*UUID\s*,\s*UUID\s*,\s*TEXT\s*,\s*BOOLEAN\s*\)`
'''
s=s[:a]+block+s[b:]
s=s.replace('`\\b(GRANT|REVOKE)', 'String.raw`\\b(GRANT|REVOKE)')
s=s.replace('`\\bALTER\\s+FUNCTION', 'String.raw`\\bALTER\\s+FUNCTION')
p.write_text(s)
