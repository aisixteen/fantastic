# Reads a `cargo llvm-cov --lcov` file; prints the crate's markdown block (#351).
# Vars: crate (name), cdir (the crate dir relative to its workspace root).
# Only SF paths under "/<cdir>/src/" count, so another crate's helpers never repeat here.
function istest(f) { return f ~ /\/test_support[^\/]*(\.rs)?(\/|$)/ || f ~ /\/tests\// || f ~ /\/tests[^\/]*\.rs$/ || f ~ /\/benches\// }
function rel(f) { if (match(f, /\/src\/(lib\/rust|tui|app)\//)) return substr(f, RSTART + 1); return f }
function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t]+$/, "", s); if (length(s) > 110) s = substr(s, 1, 107) "..."; return s }
# a cfg attribute that names `test` (and is not cfg(not(...))) marks the item it attributes:
# up to the closing brace of its block, or up to its `;`, or its trailing `,`. A line the span
# covers is test code. An inner `#![cfg(...test...)]` marks the whole file.
function istestcfg(line) {
  return line ~ /#!?\[cfg\(/ && line ~ /(^|[^a-z_])test([^a-z_]|$)/ && line !~ /not\(/
}
function load(f,   line, i, j, t, o, c, depth, opened) {
  nl = 0; delete src; delete tst
  while ((getline line < f) > 0) src[++nl] = line
  close(f)
  for (i = 1; i <= nl; i++) {
    if (!istestcfg(src[i])) continue
    if (src[i] ~ /^[ \t]*#!\[/) { for (j = 1; j <= nl; j++) tst[j] = 1; return }
    depth = 0; opened = 0
    for (j = i; j <= nl; j++) {
      tst[j] = 1
      t = src[j]
      if (j == i) sub(/^[ \t]*#\[cfg\([^\]]*\)\]/, "", t)
      else if (t ~ /^[ \t]*(#\[|\/\/)/) continue
      o = t; c = t
      o = gsub(/\{/, "{", o); c = gsub(/\}/, "}", c)
      depth += o - c
      if (o > 0) opened = 1
      if (opened && depth <= 0) break
      if (!opened && t ~ /;[ \t]*(\/\/.*)?$/) break
      if (!opened && t ~ /,[ \t]*(\/\/.*)?$/) break
    }
    i = j
  }
}
/^SF:/ {
  file = substr($0, 4)
  ok = !istest(file) && index(file, "/" cdir "/src/") > 0 && (getline probe < file) > 0
  close(file)
  if (ok) load(file)
  delete fnl; delete used; delete hit; next
}
!ok { next }
/^FN:/ { split(substr($0, 4), a, ","); name = substr($0, 4 + length(a[1]) + 1); fnl[name] = a[1]; next }
/^FNDA:/ { split(substr($0, 6), a, ","); name = substr($0, 6 + length(a[1]) + 1); hit[fnl[name]] += a[1]; next }
/^FNH:/ {
  for (name in fnl) {
    l = fnl[name] + 0
    if (hit[l] == 0 && !tst[l] && src[l] ~ /^[ \t]*pub (async )?(unsafe )?(const )?fn / && !(l in used)) {
      n = src[l]; sub(/^[ \t]*pub (async )?(unsafe )?(const )?fn /, "", n); sub(/[(<].*$/, "", n)
      pf[++npf] = sprintf("- `%s` at `%s:%d`", n, rel(file), l); used[l] = 1
    }
  }
  delete hit
  next
}
/^DA:/ {
  split(substr($0, 4), a, ","); l = a[1] + 0
  if (a[2] != 0 || (l in used) || tst[l]) next
  s = src[l]
  if (s ~ /^[ \t]*Call::[A-Za-z0-9_]+\(/ || s ~ /^[ \t]*"[a-z_0-9]+"([ \t]*\|[ \t]*"[a-z_0-9]+")*[ \t]*(if [^=]*)?=>/) {
    vh[++nvh] = sprintf("- `%s:%d` `%s`", rel(file), l, trim(s)); used[l] = 1
  } else if (s ~ /Err\(|bail!|"error"|"reason"/) {
    if (!(file in eseen)) { eseen[file] = 1; eorder[++nef] = file }
    el[file] = el[file] (el[file] == "" ? "" : ", ") l; nep++; used[l] = 1
  }
}
END {
  if (npf + nvh + nep == 0) exit
  printf "## %s\n\n", crate
  printf "Public functions (%d)\n\n", npf; for (i = 1; i <= npf; i++) print pf[i]; if (npf) print ""
  printf "Verb handlers (%d)\n\n", nvh; for (i = 1; i <= nvh; i++) print vh[i]; if (nvh) print ""
  printf "Error paths (%d), by file and line\n\n", nep
  for (i = 1; i <= nef; i++) printf "- `%s`: %s\n", rel(eorder[i]), el[eorder[i]]
  if (nep) print ""
}
