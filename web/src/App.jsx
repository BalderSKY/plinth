import React, { useEffect, useState, useCallback } from 'react';

async function api(path, opts = {}) {
  const res = await fetch(path, {
    headers: { 'Content-Type': 'application/json' },
    ...opts,
  });
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

export default function App() {
  const [status, setStatus] = useState(null);
  const [audit, setAudit] = useState(null);
  const [magpie, setMagpie] = useState(null);
  const [events, setEvents] = useState([]);
  const [manifest, setManifest] = useState(null);
  const [wsConnected, setWsConnected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState('');

  const notify = (msg) => {
    setToast(msg);
    setTimeout(() => setToast(''), 3200);
  };

  const refresh = useCallback(async () => {
    const [st, au, mp, ev, mf] = await Promise.all([
      api('/api/status'),
      api('/api/audit'),
      api('/api/magpie'),
      api('/api/events'),
      api('/api/manifest'),
    ]);
    setStatus(st);
    setAudit(au);
    setMagpie(mp);
    setEvents(ev);
    setManifest(mf);
  }, []);

  useEffect(() => {
    refresh().catch((e) => notify(`Load failed: ${e.message}`));
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${proto}://${location.host}/ws/events`);
    ws.onopen = () => setWsConnected(true);
    ws.onclose = () => setWsConnected(false);
    ws.onmessage = (msg) => {
      try {
        const ev = JSON.parse(msg.data);
        setEvents((prev) => [{ id: Date.now(), ...ev }, ...prev].slice(0, 60));
        refresh().catch(() => {});
      } catch {}
    };
    return () => ws.close();
  }, [refresh]);

  const handleApply = async () => {
    setBusy(true);
    try {
      const r = await api('/api/apply', { method: 'POST' });
      notify(`Applied ${r.applied_count} target(s), ${r.noop_count} unchanged`);
      await refresh();
    } catch (e) {
      notify(`Apply error: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };

  const handleRollback = async () => {
    setBusy(true);
    try {
      const r = await api('/api/rollback', { method: 'POST', body: '{}' });
      notify(`Rolled back ${r.snapshot_id} (${r.restored_files} files)`);
      await refresh();
    } catch (e) {
      notify(`Rollback error: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };

  const handleProfileChange = async (prof) => {
    setBusy(true);
    try {
      await api('/api/profile', { method: 'POST', body: JSON.stringify({ profile: prof }) });
      notify(`Switched profile to "${prof}"`);
      await refresh();
    } catch (e) {
      notify(`Profile error: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };

  const profiles = manifest ? Object.keys(manifest.profiles || { default: {} }) : ['default'];

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">
          <div className={`pulse ${wsConnected ? '' : 'off'}`} />
          <div>
            <h1>SUBSTRATE</h1>
            <div className="sub">Immutable Agent Environment Control Plane · Guard {wsConnected ? 'LIVE' : 'CONNECTING'}</div>
          </div>
        </div>
        <div className="actions">
          <select
            value={status?.active_profile || 'default'}
            onChange={(e) => handleProfileChange(e.target.value)}
            disabled={busy}
          >
            {profiles.map((p) => (
              <option key={p} value={p}>profile: {p}</option>
            ))}
          </select>
          <button onClick={() => refresh()} disabled={busy}>Refresh</button>
          <button className="primary" onClick={handleApply} disabled={busy}>Apply Manifest</button>
          <button className="danger" onClick={handleRollback} disabled={busy}>Rollback Latest</button>
        </div>
      </header>

      <section className="kpis">
        <div className="kpi">
          <div className="label">Managed Targets</div>
          <div className="val accent">{status?.total_managed ?? '—'}</div>
        </div>
        <div className="kpi">
          <div className="label">Drifted Targets</div>
          <div className={`val ${status?.total_drifted ? 'err' : 'ok'}`}>
            {status?.total_drifted ?? '—'}
          </div>
        </div>
        <div className="kpi">
          <div className="label">Installed Skills</div>
          <div className="val">{audit?.budget?.total_skills_installed ?? '—'}</div>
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
            <span className="tag classA">Class A = RO Symlink</span>
            <span className="tag classB">Class B = Field Patch</span>
          </div>
          {!status || status.harnesses.length === 0 ? (
            <div className="empty">No managed targets yet. Run <code>substrate init --import-local</code> and <code>substrate apply</code>.</div>
          ) : (
            <table>
              <thead>
                <tr>
                  <th>Harness</th>
                  <th>Class</th>
                  <th>Target Path</th>
                  <th>State</th>
                </tr>
              </thead>
              <tbody>
                {status.harnesses.flatMap((h) =>
                  h.targets.map((t) => (
                    <tr key={t.target_path}>
                      <td><strong>{h.harness}</strong></td>
                      <td>
                        <span className={`tag ${t.class === 'class_a' ? 'classA' : 'classB'}`}>
                          {t.class === 'class_a' ? 'Class A' : 'Class B'}
                        </span>
                      </td>
                      <td className="mono">{t.target_path}</td>
                      <td>
                        <span className={`tag ${t.intact ? 'ok' : 'err'}`}>
                          {t.intact ? 'INTACT' : 'DRIFTED'}
                        </span>
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          )}
        </section>

        <div>
          <section className="card">
            <div className="card-head">
              <h2>Magpie Supply Layer Coexistence</h2>
              <span className="tag ok">{magpie?.gateway?.addr || 'not configured'}</span>
            </div>
            {magpie?.detected ? (
              <>
                <div style={{ fontSize: 12, color: 'var(--muted)', marginBottom: 10 }}>
                  Version {magpie.gateway?.version || '?'} · PID {magpie.gateway?.pid || '—'}
                </div>
                {Object.entries(magpie.applied_harnesses || {}).map(([h, m]) => (
                  <div key={h} style={{ display: 'flex', justifyContent: 'space-between', padding: '4px 0', fontSize: 12.5 }}>
                    <span><strong>{h}</strong></span>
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

          <section className="card">
            <div className="card-head">
              <h2>Startup Context Token Budget</h2>
            </div>
            {(audit?.budget?.per_harness || []).map((b) => {
              const pct = Math.min(100, Math.round((b.estimated_tokens / 16000) * 100));
              return (
                <div className="budget-row" key={b.harness}>
                  <div className="budget-meta">
                    <span><strong>{b.harness}</strong> ({b.mcp_count} MCP · {b.skills_count} skills)</span>
                    <span className="mono">~{b.estimated_tokens.toLocaleString()} tok</span>
                  </div>
                  <div className="bar-bg">
                    <div className={`bar-fill ${b.estimated_tokens > 12000 ? 'warn' : ''}`} style={{ width: `${pct}%` }} />
                  </div>
                </div>
              );
            })}
          </section>
        </div>
      </div>

      <section className="card">
        <div className="card-head">
          <h2>Live Drift Guard & Audit Log</h2>
          <span className="tag ok">{events.length} events</span>
        </div>
        {events.length === 0 ? (
          <div className="empty">No audit or drift events recorded yet.</div>
        ) : (
          <table>
            <thead>
              <tr>
                <th>Timestamp</th>
                <th>Event</th>
                <th>Harness</th>
                <th>Target</th>
                <th>Latency</th>
                <th>Detail</th>
              </tr>
            </thead>
            <tbody>
              {events.map((ev) => (
                <tr key={ev.id}>
                  <td className="mono">{(ev.ts || '').slice(11, 19)}</td>
                  <td>
                    <span className={`tag ${ev.healed ? 'ok' : ev.event_type === 'circuit_breaker' ? 'err' : 'warn'}`}>
                      {ev.event_type}
                    </span>
                  </td>
                  <td>{ev.harness}</td>
                  <td className="mono">{ev.target_path}</td>
                  <td className="mono">{ev.latency_ms ? `${ev.latency_ms.toFixed(2)}ms` : '—'}</td>
                  <td>{ev.detail}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>

      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}
