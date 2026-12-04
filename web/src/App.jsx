import React, { useEffect, useState, useCallback, useRef } from 'react';

async function api(path, opts = {}) {
  const res = await fetch(path, {
    headers: { 'Content-Type': 'application/json', ...(opts.headers || {}) },
    ...opts,
  });
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

const TABS = [
  ['overview', 'Overview'],
  ['mcp', 'MCP Servers'],
  ['skills', 'Skills & Budget'],
  ['audit', 'Hooks & Audit'],
  ['snapshots', 'Snapshots & GC'],
  ['manifest', 'Manifest Editor'],
];

export default function App() {
  const [tab, setTab] = useState('overview');
  const [loading, setLoading] = useState(true);
  const [status, setStatus] = useState(null);
  const [audit, setAudit] = useState(null);
  const [skills, setSkills] = useState(null);
  const [mcpHealth, setMcpHealth] = useState(null);
  const [guardStatus, setGuardStatus] = useState(null);
  const [snapshots, setSnapshots] = useState([]);
  const [snapDiff, setSnapDiff] = useState(null);
  const [magpie, setMagpie] = useState(null);
  const [events, setEvents] = useState([]);
  const [manifest, setManifest] = useState(null);
  const [tomlText, setTomlText] = useState('');
  const [tomlErr, setTomlErr] = useState('');

  const [skillQuery, setSkillQuery] = useState('');
  const [skillFilter, setSkillFilter] = useState('all');
  const [auditFilter, setAuditFilter] = useState('all');

  const [wsConnected, setWsConnected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirmAction, setConfirmAction] = useState(null);
  const [toast, setToast] = useState('');
  const retryRef = useRef(1000);

  const notify = (msg) => {
    setToast(msg);
    setTimeout(() => setToast(''), 3500);
  };

  const refresh = useCallback(async () => {
    const [st, au, sk, mh, gs, sn, mp, ev, mf, mt] = await Promise.all([
      api('/api/status'),
      api('/api/audit'),
      api('/api/skills'),
      api('/api/mcp/health'),
      api('/api/guard/status'),
      api('/api/snapshots'),
      api('/api/magpie'),
      api('/api/events'),
      api('/api/manifest'),
      api('/api/manifest/toml'),
    ]);
    setStatus(st);
    setAudit(au);
    setSkills(sk);
    setMcpHealth(mh);
    setGuardStatus(gs);
    setSnapshots(sn);
    setMagpie(mp);
    setEvents(ev);
    setManifest(mf);
    setTomlText((prev) => prev || mt.toml);
    setLoading(false);
  }, []);

  useEffect(() => {
    refresh().catch((e) => {
      setLoading(false);
      notify(`Load failed: ${e.message}`);
    });

    let ws;
    let timer;
    let alive = true;
    const connect = () => {
      const proto = location.protocol === 'https:' ? 'wss' : 'ws';
      ws = new WebSocket(`${proto}://${location.host}/ws/events`);
      ws.onopen = () => {
        setWsConnected(true);
        retryRef.current = 1000;
      };
      ws.onclose = () => {
        setWsConnected(false);
        if (alive) {
          timer = setTimeout(connect, retryRef.current);
          retryRef.current = Math.min(10000, retryRef.current * 1.5);
        }
      };
      ws.onmessage = (msg) => {
        try {
          const ev = JSON.parse(msg.data);
          setEvents((prev) => [{ id: Date.now(), ...ev }, ...prev].slice(0, 80));
          refresh().catch(() => {});
        } catch {}
      };
    };
    connect();
    return () => {
      alive = false;
      clearTimeout(timer);
      ws && ws.close();
    };
  }, [refresh]);

  const runAction = async (label, fn) => {
    setBusy(true);
    try {
      await fn();
      await refresh();
      notify(label);
    } catch (e) {
      notify(`Error: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };

  const handleExportBundle = async () => {
    try {
      const bundle = await api('/api/bundle/export');
      const blob = new Blob([JSON.stringify(bundle, null, 2)], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `substrate-bundle-${bundle.bundle_sha256.slice(0, 8)}.json`;
      a.click();
      URL.revokeObjectURL(url);
      notify('Exported secret-redacted portable bundle');
    } catch (e) {
      notify(`Export failed: ${e.message}`);
    }
  };

  const profiles = manifest ? Object.keys(manifest.profiles || { default: {} }) : ['default'];

  const filteredSkills = (skills?.skills || []).filter((s) => {
    if (skillQuery && !s.name.toLowerCase().includes(skillQuery.toLowerCase())) return false;
    if (skillFilter === 'warn') return s.warnings.length > 0;
    if (skillFilter === 'sec') return s.security_flags.length > 0;
    return true;
  });

  const filteredFindings = (audit?.findings || []).filter((f) =>
    auditFilter === 'all' ? true : f.severity === auditFilter
  );

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">
          <div className={`pulse ${wsConnected && !guardStatus?.paused ? '' : 'off'}`} />
          <div>
            <h1>SUBSTRATE</h1>
            <div className="sub">
              Immutable Agent Environment Control Plane · Guard{' '}
              {guardStatus?.paused ? 'PAUSED' : wsConnected ? 'LIVE' : 'RECONNECTING'}
            </div>
          </div>
        </div>
        <div className="actions">
          <select
            aria-label="Active profile"
            value={status?.active_profile || 'default'}
            onChange={(e) =>
              runAction(`Switched to profile "${e.target.value}"`, () =>
                api('/api/profile', { method: 'POST', body: JSON.stringify({ profile: e.target.value }) })
              )
            }
            disabled={busy}
          >
            {profiles.map((p) => (
              <option key={p} value={p}>profile: {p}</option>
            ))}
          </select>

          {guardStatus?.paused ? (
            <button
              className="warn"
              onClick={() => runAction('Guard resumed', () => api('/api/guard/resume', { method: 'POST', body: '{}' }))}
              disabled={busy}
            >
              Resume Guard
            </button>
          ) : (
            <button
              onClick={() =>
                runAction('Guard paused for 5m maintenance window', () =>
                  api('/api/guard/pause', { method: 'POST', body: JSON.stringify({ duration_secs: 300 }) })
                )
              }
              disabled={busy}
            >
              Pause 5m
            </button>
          )}

          {guardStatus?.tripped_breakers?.length > 0 && (
            <button
              className="danger"
              onClick={() =>
                runAction('Circuit breakers reset', () =>
                  api('/api/guard/reset-breakers', { method: 'POST', body: '{}' })
                )
              }
              disabled={busy}
            >
              Reset Breakers ({guardStatus.tripped_breakers.length})
            </button>
          )}

          <button onClick={handleExportBundle} disabled={busy}>Export Bundle</button>
          <button
            className="primary"
            onClick={() => runAction('Manifest applied', () => api('/api/apply', { method: 'POST' }))}
            disabled={busy}
          >
            Apply Manifest
          </button>
        </div>
      </header>

      <nav className="tabs" role="tablist" aria-label="Console sections">
        {TABS.map(([key, label]) => (
          <button
            key={key}
            role="tab"
            aria-selected={tab === key}
            className={`tab ${tab === key ? 'active' : ''}`}
            onClick={() => setTab(key)}
          >
            {label}
          </button>
        ))}
      </nav>

      {confirmAction && (
        <div className="confirm-bar" role="alert">
          <span>{confirmAction.message}</span>
          <div className="actions">
            <button className="sm" onClick={() => setConfirmAction(null)}>Cancel</button>
            <button
              className="sm danger"
              onClick={() => {
                const act = confirmAction;
                setConfirmAction(null);
                runAction(act.doneMsg, act.run);
              }}
            >
              Confirm
            </button>
          </div>
        </div>
      )}

      {loading ? (
        <div className="card">
          <div className="skeleton" style={{ width: '40%' }} />
          <div className="skeleton" style={{ width: '90%' }} />
          <div className="skeleton" style={{ width: '75%' }} />
        </div>
      ) : (
        <>
          {tab === 'overview' && (
            <>
              <section className="kpis">
                <div className="kpi">
                  <div className="label">Managed Targets</div>
                  <div className="val accent">{status?.total_managed ?? 0}</div>
                </div>
                <div className="kpi">
                  <div className="label">Drifted Targets</div>
                  <div className={`val ${status?.total_drifted ? 'err' : 'ok'}`}>{status?.total_drifted ?? 0}</div>
                </div>
                <div className="kpi">
                  <div className="label">Guard Auto-Heals</div>
                  <div className="val">{guardStatus?.total_heals ?? 0}</div>
                </div>
                <div className="kpi">
                  <div className="label">Magpie Supply Gateway</div>
                  <div className={`val ${magpie?.gateway?.running ? 'ok' : ''}`}>
                    {magpie?.gateway?.running ? 'ONLINE' : magpie?.detected ? 'IDLE' : 'N/A'}
                  </div>
                </div>
              </section>

              <div className="grid-2">
                <section className="card">
                  <div className="card-head">
                    <h2>Harness × Managed Environment Matrix</h2>
                    <div className="actions">
                      <span className="tag classA">Class A = RO Symlink</span>
                      <span className="tag classB">Class B = Field Patch</span>
                    </div>
                  </div>
                  {status?.harnesses?.length ? (
                    <table>
                      <thead>
                        <tr><th>Harness</th><th>Class</th><th>Target Path</th><th>State</th></tr>
                      </thead>
                      <tbody>
                        {status.harnesses.flatMap((h) =>
                          h.targets.map((t) => (
                            <tr key={t.target_path}>
                              <td><strong>{h.harness}</strong></td>
                              <td><span className={`tag ${t.class === 'class_a' ? 'classA' : 'classB'}`}>{t.class === 'class_a' ? 'Class A' : 'Class B'}</span></td>
                              <td className="mono">{t.target_path}</td>
                              <td><span className={`tag ${t.intact ? 'ok' : 'err'}`}>{t.intact ? 'INTACT' : 'DRIFTED'}</span></td>
                            </tr>
                          ))
                        )}
                      </tbody>
                    </table>
                  ) : (
                    <div className="empty">No managed targets yet.</div>
                  )}
                </section>

                <section className="card">
                  <div className="card-head">
                    <h2>Magpie Supply Layer Coexistence</h2>
                    <span className="tag ok">{magpie?.gateway?.addr || 'not detected'}</span>
                  </div>
                  {magpie?.detected ? (
                    <>
                      <div style={{ fontSize: 12, color: 'var(--muted)', marginBottom: 10 }}>
                        Version {magpie.gateway?.version || '?'} · PID {magpie.gateway?.pid || '—'}
                      </div>
                      {Object.entries(magpie.applied_harnesses || {}).map(([h, m]) => (
                        <div key={h} style={{ display: 'flex', justifyContent: 'space-between', padding: '4px 0', fontSize: 12.5 }}>
                          <strong>{h}</strong>
                          <span className="mono" style={{ color: 'var(--accent)' }}>{m}</span>
                        </div>
                      ))}
                      {(magpie.library_overlap_warnings || []).map((w, i) => (
                        <div key={i} style={{ marginTop: 10 }} className="tag warn">{w}</div>
                      ))}
                    </>
                  ) : (
                    <div className="empty">No local ~/.config/magpie detected.</div>
                  )}
                </section>
              </div>

              <section className="card">
                <div className="card-head">
                  <h2>Live Drift Guard & Audit Feed</h2>
                  <span className="tag ok">{events.length} events</span>
                </div>
                <table>
                  <thead>
                    <tr><th>Time</th><th>Event</th><th>Harness</th><th>Target</th><th>Latency</th><th>Detail</th></tr>
                  </thead>
                  <tbody>
                    {events.slice(0, 25).map((ev) => (
                      <tr key={ev.id}>
                        <td className="mono">{(ev.ts || '').slice(11, 19)}</td>
                        <td><span className={`tag ${ev.healed ? 'ok' : ev.event_type === 'circuit_breaker' ? 'err' : 'warn'}`}>{ev.event_type}</span></td>
                        <td>{ev.harness}</td>
                        <td className="mono">{ev.target_path}</td>
                        <td className="mono">{ev.latency_ms ? `${ev.latency_ms.toFixed(2)}ms` : '—'}</td>
                        <td>{ev.detail}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </section>
            </>
          )}

          {tab === 'mcp' && (
            <section className="card">
              <div className="card-head">
                <h2>MCP Servers ({mcpHealth?.total ?? 0})</h2>
                <div className="actions">
                  <span className="tag ok">{mcpHealth?.healthy ?? 0} healthy</span>
                  <span className="tag warn">{mcpHealth?.degraded ?? 0} degraded</span>
                  <span className="tag err">{mcpHealth?.unhealthy ?? 0} unhealthy</span>
                </div>
              </div>
              <table>
                <thead>
                  <tr><th>Server</th><th>Status</th><th>Binary / Endpoint</th><th>Issues</th><th>Action</th></tr>
                </thead>
                <tbody>
                  {(mcpHealth?.servers || []).map((s) => (
                    <tr key={s.name}>
                      <td><strong>{s.name}</strong></td>
                      <td>
                        <span className={`tag ${s.status === 'healthy' ? 'ok' : s.status === 'disabled' ? 'muted' : s.status === 'degraded' ? 'warn' : 'err'}`}>
                          {s.status.toUpperCase()}
                        </span>
                      </td>
                      <td className="mono">{s.resolved_binary || manifest?.mcp_servers?.[s.name]?.url || '—'}</td>
                      <td>{s.issues.length ? s.issues.join(' · ') : <span style={{ color: 'var(--muted)' }}>None</span>}</td>
                      <td>
                        <button
                          className="sm"
                          disabled={busy}
                          onClick={() =>
                            runAction(`Toggled MCP "${s.name}"`, () =>
                              api(`/api/mcp/${encodeURIComponent(s.name)}/toggle`, { method: 'POST' })
                            )
                          }
                        >
                          {s.status === 'disabled' ? 'Enable' : 'Disable'}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </section>
          )}

          {tab === 'skills' && (
            <>
              <section className="card">
                <div className="card-head"><h2>Startup Context Token Budget</h2></div>
                {(audit?.budget?.per_harness || []).map((b) => {
                  const pct = Math.min(100, Math.round((b.estimated_tokens / (manifest?.max_startup_tokens || 12000)) * 100));
                  return (
                    <div className="budget-row" key={b.harness}>
                      <div className="budget-meta">
                        <span><strong>{b.harness}</strong> ({b.mcp_count} MCP · {b.skills_count} skills)</span>
                        <span className="mono">~{b.estimated_tokens.toLocaleString()} tok</span>
                      </div>
                      <div className="bar-bg">
                        <div className={`bar-fill ${b.estimated_tokens > (manifest?.max_startup_tokens || 12000) ? 'warn' : ''}`} style={{ width: `${pct}%` }} />
                      </div>
                    </div>
                  );
                })}
              </section>

              <section className="card">
                <div className="card-head">
                  <h2>Installed Skills ({skills?.total_enabled ?? 0}/{skills?.total_installed ?? 0} enabled · ~{skills?.total_frontmatter_tokens ?? 0} fm tok)</h2>
                  <div className="actions">
                    <input
                      aria-label="Filter skills"
                      placeholder="Search skill name..."
                      value={skillQuery}
                      onChange={(e) => setSkillQuery(e.target.value)}
                    />
                    <button className={`sm ${skillFilter === 'all' ? 'primary' : ''}`} onClick={() => setSkillFilter('all')}>All</button>
                    <button className={`sm ${skillFilter === 'warn' ? 'primary' : ''}`} onClick={() => setSkillFilter('warn')}>Bloat/Lint</button>
                    <button className={`sm ${skillFilter === 'sec' ? 'primary' : ''}`} onClick={() => setSkillFilter('sec')}>Security</button>
                  </div>
                </div>
                {(skills?.duplicates || []).map((d) => (
                  <div key={d.skill_name} style={{ marginBottom: 8 }} className="tag warn">
                    Duplicate skill `{d.skill_name}` in {d.locations.length} locations
                  </div>
                ))}
                {(skills?.overlaps || []).map((o, i) => (
                  <div key={i} style={{ marginBottom: 8, marginLeft: 6 }} className="tag warn">
                    Overlap: {o.skill_a} ↔ {o.skill_b} (Jaccard {o.similarity})
                  </div>
                ))}
                <table>
                  <thead>
                    <tr><th>Skill</th><th>State</th><th>FM Tok</th><th>Body Lines</th><th>Warnings / Security</th></tr>
                  </thead>
                  <tbody>
                    {filteredSkills.slice(0, 60).map((s) => (
                      <tr key={s.name}>
                        <td className="mono"><strong>{s.name}</strong></td>
                        <td><span className={`tag ${s.enabled ? 'ok' : 'muted'}`}>{s.enabled ? 'ON' : 'OFF'}</span></td>
                        <td className="mono">{s.estimated_frontmatter_tokens}</td>
                        <td className="mono">{s.body_lines}</td>
                        <td>
                          {s.security_flags.map((f, i) => <span key={`s${i}`} className="tag err" style={{ marginRight: 6 }}>{f}</span>)}
                          {s.warnings.map((w, i) => <span key={`w${i}`} className="tag warn" style={{ marginRight: 6 }}>{w}</span>)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </section>
            </>
          )}

          {tab === 'audit' && (
            <section className="card">
              <div className="card-head">
                <h2>Environment & Hook Security Audit ({filteredFindings.length})</h2>
                <div className="actions">
                  {['all', 'error', 'warn', 'info'].map((sev) => (
                    <button key={sev} className={`sm ${auditFilter === sev ? 'primary' : ''}`} onClick={() => setAuditFilter(sev)}>
                      {sev.toUpperCase()}
                    </button>
                  ))}
                </div>
              </div>
              {filteredFindings.length === 0 ? (
                <div className="empty">Zero audit findings for this filter.</div>
              ) : (
                <table>
                  <thead><tr><th>Severity</th><th>Category</th><th>Harness</th><th>Message</th></tr></thead>
                  <tbody>
                    {filteredFindings.map((f, idx) => (
                      <tr key={idx}>
                        <td><span className={`tag ${f.severity === 'error' ? 'err' : f.severity === 'warn' ? 'warn' : 'muted'}`}>{f.severity.toUpperCase()}</span></td>
                        <td className="mono">{f.category}</td>
                        <td>{f.harness}</td>
                        <td>{f.message}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </section>
          )}

          {tab === 'snapshots' && (
            <section className="card">
              <div className="card-head">
                <h2>Snapshots & CAS Garbage Collection ({snapshots.length})</h2>
                <div className="actions">
                  <button
                    className="sm primary"
                    disabled={busy}
                    onClick={() => runAction('Created verified snapshot', () => api('/api/snapshots/create', { method: 'POST' }))}
                  >
                    Create Verified Snapshot
                  </button>
                  <button
                    className="sm warn"
                    disabled={busy}
                    onClick={() =>
                      setConfirmAction({
                        message: 'Run GC keeping the 10 newest snapshots and deleting unreferenced CAS blobs?',
                        doneMsg: 'GC completed',
                        run: () => api('/api/gc', { method: 'POST', body: JSON.stringify({ keep_snapshots: 10, dry_run: false }) }),
                      })
                    }
                  >
                    Run GC (Keep 10)
                  </button>
                </div>
              </div>
              <table>
                <thead><tr><th>Snapshot ID</th><th>Created At</th><th>Reason</th><th>Actions</th></tr></thead>
                <tbody>
                  {snapshots.map((s) => (
                    <tr key={s.id}>
                      <td className="mono">{s.id}</td>
                      <td className="mono">{s.created_at.slice(0, 19).replace('T', ' ')}</td>
                      <td>{s.reason}</td>
                      <td className="actions">
                        <button
                          className="sm"
                          onClick={async () => {
                            const d = await api(`/api/snapshots/${encodeURIComponent(s.id)}/diff`);
                            setSnapDiff({ id: s.id, entries: d });
                          }}
                        >
                          Diff
                        </button>
                        <button
                          className="sm danger"
                          onClick={() =>
                            setConfirmAction({
                              message: `Rollback managed files to snapshot ${s.id}? (A pre-rollback safety snapshot will be created automatically.)`,
                              doneMsg: `Rolled back to ${s.id}`,
                              run: () => api('/api/rollback', { method: 'POST', body: JSON.stringify({ snapshot_id: s.id }) }),
                            })
                          }
                        >
                          Rollback
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {snapDiff && (
                <div style={{ marginTop: 16 }}>
                  <h3 style={{ fontSize: 13, marginBottom: 8 }}>Snapshot Diff: <span className="mono">{snapDiff.id}</span></h3>
                  <table>
                    <thead><tr><th>Status</th><th>Target Path</th></tr></thead>
                    <tbody>
                      {snapDiff.entries.map((e) => (
                        <tr key={e.target_path}>
                          <td><span className={`tag ${e.status === 'unchanged' ? 'ok' : 'warn'}`}>{e.status}</span></td>
                          <td className="mono">{e.target_path}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </section>
          )}

          {tab === 'manifest' && (
            <section className="card">
              <div className="card-head">
                <h2>Declarative Manifest Editor (<code>env.toml</code>)</h2>
                <div className="actions">
                  <button
                    className="sm primary"
                    disabled={busy}
                    onClick={async () => {
                      setTomlErr('');
                      try {
                        await api('/api/manifest/toml', { method: 'PUT', body: JSON.stringify({ toml: tomlText }) });
                        await refresh();
                        notify('Manifest validated, saved & reloaded');
                      } catch (e) {
                        setTomlErr(e.message);
                      }
                    }}
                  >
                    Validate & Save
                  </button>
                </div>
              </div>
              {tomlErr && <div className="confirm-bar" style={{ marginBottom: 12 }}><span className="mono">{tomlErr}</span></div>}
              <textarea
                aria-label="env.toml editor"
                className="editor"
                value={tomlText}
                onChange={(e) => setTomlText(e.target.value)}
                spellCheck={false}
              />
            </section>
          )}
        </>
      )}

      {toast && <div className="toast" role="status">{toast}</div>}
    </div>
  );
}
