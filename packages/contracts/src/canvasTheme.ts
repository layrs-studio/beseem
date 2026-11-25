/**
 * Beseem's design kit, injected at the top of every canvas so views built by the AI look
 * like the app (see DESIGN.md, "Bureau"): warm paper, Fraunces titles and DM Sans text
 * (fonts embedded by the host), one soft colour per category, gentle motion, light and
 * dark. The view's own styles come after and can override anything. Documented for the AI
 * in crates/beseem-server/src/prompt.rs (CANVAS_DESIGN_DOC): keep both in sync.
 */
export const CANVAS_THEME_CSS = `
:root {
  --bs-bg: #fffaf2; --bs-surface: #fffaf2; --bs-surface-2: #f4ecdf; --bs-surface-3: #e9dfcc;
  --bs-text: #2b2620; --bs-text-2: #5a5045; --bs-muted: #8a7f70; --bs-line: #e4d9c6; --bs-line-strong: #d3c4aa;
  --bs-accent: #c8643b; --bs-accent-hover: #b5552e; --bs-accent-soft: #f4dccf; --bs-on-accent: #ffffff; --bs-focus: rgba(200,100,59,.28);
  --bs-clay: #c8643b; --bs-clay-soft: #f4dccf; --bs-sage: #6f9455; --bs-sage-soft: #dfe8d3;
  --bs-sky: #5f8bb0; --bs-sky-soft: #e0eaf2; --bs-honey: #c48a1f; --bs-honey-soft: #f6e3c2;
  --bs-rose: #b9636f; --bs-rose-soft: #f3dde0; --bs-teal: #3f8f83; --bs-teal-soft: #d6ebe6;
  --bs-success: #3c6b2c; --bs-success-soft: #dfe8d3; --bs-warning: #8a5a12; --bs-warning-soft: #f6e3c2;
  --bs-danger: #a8402c; --bs-danger-soft: #f6d9d0; --bs-info: #2f5f86; --bs-info-soft: #e0eaf2;
  --bs-radius-sm: 9px; --bs-radius: 14px; --bs-radius-lg: 20px;
  --bs-shadow-sm: 0 1px 2px rgba(70,50,25,.06); --bs-shadow: 0 1px 2px rgba(70,50,25,.05),0 10px 26px -14px rgba(70,50,25,.28);
  --bs-shadow-lg: 0 2px 6px rgba(70,50,25,.06),0 26px 60px -22px rgba(70,50,25,.38);
  --bs-font: "DM Sans Variable","DM Sans","Segoe UI",system-ui,sans-serif;
  --bs-font-serif: "Fraunces Variable","Fraunces",Georgia,serif;
  --bs-mono: ui-monospace,"Cascadia Code",Consolas,monospace;
  --bs-spring: cubic-bezier(.34,1.4,.64,1); --bs-out: cubic-bezier(.22,1,.36,1);
  color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bs-bg: #2a251f; --bs-surface: #2a251f; --bs-surface-2: #312b24; --bs-surface-3: #3b342b;
    --bs-text: #f1e9dc; --bs-text-2: #d6cbbb; --bs-muted: #a69a88; --bs-line: #3a332a; --bs-line-strong: #4b4236;
    --bs-accent: #e07a4f; --bs-accent-hover: #ea8a61; --bs-accent-soft: #4a2e22; --bs-on-accent: #1e1915; --bs-focus: rgba(224,122,79,.35);
    --bs-clay: #e8a07e; --bs-clay-soft: #4a2e22; --bs-sage: #a6c98a; --bs-sage-soft: #33402b;
    --bs-sky: #93b7d6; --bs-sky-soft: #26313a; --bs-honey: #f0bd5e; --bs-honey-soft: #4a3a1c;
    --bs-rose: #e0a0a8; --bs-rose-soft: #45292d; --bs-teal: #7ec3b6; --bs-teal-soft: #20383a;
    --bs-success: #b5d79a; --bs-success-soft: #33402b; --bs-warning: #f4cf8a; --bs-warning-soft: #4a3a1c;
    --bs-danger: #f0a28e; --bs-danger-soft: #4a2a22; --bs-info: #a9c8e6; --bs-info-soft: #26313a;
    --bs-shadow-sm: 0 1px 2px rgba(0,0,0,.3); --bs-shadow: 0 1px 2px rgba(0,0,0,.3),0 12px 28px -14px rgba(0,0,0,.6);
    --bs-shadow-lg: 0 2px 8px rgba(0,0,0,.35),0 30px 70px -24px rgba(0,0,0,.75);
    color-scheme: dark;
  }
}
*,*::before,*::after { box-sizing: border-box; }
html,body { margin: 0; }
body { background: var(--bs-bg); color: var(--bs-text); font: 14.5px/1.55 var(--bs-font); -webkit-font-smoothing: antialiased; }
h1,h2,h3,h4 { margin: 0 0 .4em; font-family: var(--bs-font-serif); font-optical-sizing: auto; letter-spacing: -.01em; line-height: 1.15; }
h1 { font-size: 30px; font-weight: 600; } h2 { font-size: 20px; font-weight: 600; } h3 { font-size: 16px; font-weight: 600; }
p { margin: 0 0 .6em; }
a { color: var(--bs-accent); font-weight: 600; text-underline-offset: 3px; }
button,input,select,textarea { font: inherit; color: inherit; }
::selection { background: var(--bs-honey-soft); color: var(--bs-text); }
:focus-visible { outline: 2px solid var(--bs-accent); outline-offset: 2px; }
* { scrollbar-width: thin; scrollbar-color: var(--bs-surface-3) transparent; }

.bs-page { max-width: 1140px; margin: 0 auto; padding: 30px clamp(16px,4vw,40px) 44px; }
.bs-header { display: flex; align-items: flex-end; justify-content: space-between; gap: 16px; flex-wrap: wrap; margin-bottom: 24px; }
.bs-title { font: 600 clamp(28px,4vw,38px)/1.08 var(--bs-font-serif); letter-spacing: -.02em; margin: 0; }
.bs-subtitle { color: var(--bs-text-2); margin: 6px 0 0; }
.bs-eyebrow { display: inline-flex; align-items: center; gap: 7px; font: 600 13px/1 var(--bs-font); color: var(--bs-text-2); margin-bottom: 10px; }
.bs-eyebrow::before { content: ""; width: 8px; height: 8px; border-radius: 50%; background: var(--bs-sage); }
.bs-mark { font-style: italic; color: var(--bs-accent); }
.bs-stack { display: flex; flex-direction: column; gap: 12px; }
.bs-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.bs-spacer { flex: 1; }
.bs-grid { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill,minmax(230px,1fr)); }
.bs-muted { color: var(--bs-muted); }
.bs-small { font-size: 12.5px; }

.bs-card { background: var(--bs-surface); border: 1px solid var(--bs-line); border-radius: var(--bs-radius-lg); padding: 18px 20px; box-shadow: var(--bs-shadow-sm); transition: transform .26s var(--bs-spring), box-shadow .26s var(--bs-out); }
.bs-card.interactive { cursor: pointer; }
.bs-card.interactive:hover { box-shadow: var(--bs-shadow); transform: translateY(-2px); }
.bs-card.interactive:active { transform: scale(.985); }
.bs-card-title { font: 600 16px/1.25 var(--bs-font-serif); margin: 0 0 10px; display: flex; align-items: center; gap: 8px; }

.bs-stat { --c: var(--bs-text); --c-soft: var(--bs-surface-2); background: var(--c-soft); border-radius: var(--bs-radius-lg); padding: 15px 18px; }
.bs-stat.sage { --c: var(--bs-sage); --c-soft: var(--bs-sage-soft); } .bs-stat.sky { --c: var(--bs-sky); --c-soft: var(--bs-sky-soft); }
.bs-stat.honey { --c: var(--bs-honey); --c-soft: var(--bs-honey-soft); } .bs-stat.clay { --c: var(--bs-clay); --c-soft: var(--bs-clay-soft); }
.bs-stat.rose { --c: var(--bs-rose); --c-soft: var(--bs-rose-soft); } .bs-stat.teal { --c: var(--bs-teal); --c-soft: var(--bs-teal-soft); }
.bs-stat-label { color: var(--bs-text-2); font-size: 13px; font-weight: 550; }
.bs-stat-value { font: 600 32px/1.05 var(--bs-font-serif); margin-top: 6px; font-variant-numeric: tabular-nums; color: var(--bs-text); }
.bs-stat-trend { font-size: 12.5px; font-weight: 650; margin-top: 4px; color: var(--c); }
.bs-stat-trend.up { color: var(--bs-success); } .bs-stat-trend.down { color: var(--bs-danger); }

.bs-btn { display: inline-flex; align-items: center; justify-content: center; gap: 7px; height: 36px; padding: 0 15px; border: 1px solid var(--bs-line-strong); border-radius: 12px; background: var(--bs-surface); color: var(--bs-text); font-weight: 600; cursor: pointer; white-space: nowrap; box-shadow: var(--bs-shadow-sm); transition: transform .24s var(--bs-spring), box-shadow .24s var(--bs-out), background .15s, border-color .15s; }
.bs-btn:hover:not(:disabled) { transform: translateY(-1px); box-shadow: var(--bs-shadow); border-color: var(--bs-muted); }
.bs-btn:active:not(:disabled) { transform: scale(.97); }
.bs-btn:disabled { opacity: .5; cursor: default; }
.bs-btn-primary { background: var(--bs-accent); border-color: transparent; color: var(--bs-on-accent); }
.bs-btn-primary:hover:not(:disabled) { background: var(--bs-accent-hover); border-color: transparent; }
.bs-btn-soft { background: var(--bs-accent-soft); border-color: transparent; color: var(--bs-accent); box-shadow: none; }
.bs-btn-ghost { background: transparent; border-color: transparent; box-shadow: none; color: var(--bs-text-2); }
.bs-btn-ghost:hover:not(:disabled) { background: var(--bs-surface-2); transform: none; box-shadow: none; border-color: transparent; }
.bs-btn-danger { color: var(--bs-danger); }
.bs-btn-sm { height: 30px; padding: 0 11px; font-size: 13px; border-radius: 10px; }

.bs-input,.bs-select,.bs-textarea { width: 100%; border: 1px solid var(--bs-line-strong); background: var(--bs-surface); color: var(--bs-text); border-radius: 12px; padding: 9px 13px; transition: border-color .15s, box-shadow .26s var(--bs-out); }
.bs-input:hover,.bs-select:hover,.bs-textarea:hover { border-color: var(--bs-muted); }
.bs-input:focus,.bs-select:focus,.bs-textarea:focus { outline: none; border-color: var(--bs-accent); box-shadow: inset 0 0 0 .5px var(--bs-accent); }
.bs-label { display: flex; flex-direction: column; gap: 5px; font-size: 13px; font-weight: 600; color: var(--bs-text-2); }
input[type=checkbox],input[type=radio] { accent-color: var(--bs-accent); }

.bs-badge { display: inline-flex; align-items: center; gap: 5px; border-radius: 999px; padding: 1px 9px; font-size: 12px; font-weight: 650; background: var(--bs-surface-2); color: var(--bs-text-2); white-space: nowrap; }
.bs-badge.sage,.bs-badge.success { background: var(--bs-sage-soft); color: var(--bs-success); }
.bs-badge.honey,.bs-badge.warning { background: var(--bs-honey-soft); color: var(--bs-warning); }
.bs-badge.clay,.bs-badge.danger { background: var(--bs-danger-soft); color: var(--bs-danger); }
.bs-badge.sky,.bs-badge.info { background: var(--bs-sky-soft); color: var(--bs-info); }
.bs-badge.rose { background: var(--bs-rose-soft); color: var(--bs-rose); } .bs-badge.teal { background: var(--bs-teal-soft); color: var(--bs-teal); }
.bs-dot { display: inline-block; width: 9px; height: 9px; border-radius: 50%; background: var(--c, var(--bs-sage)); }

.bs-table-wrap { overflow: auto; border: 1px solid var(--bs-line); border-radius: var(--bs-radius-lg); background: var(--bs-surface); box-shadow: var(--bs-shadow-sm); }
.bs-table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
.bs-table th { text-align: left; font-size: 12.5px; font-weight: 600; color: var(--bs-muted); padding: 11px 15px; border-bottom: 1px solid var(--bs-line); background: var(--bs-surface-2); position: sticky; top: 0; }
.bs-table td { padding: 11px 15px; border-bottom: 1px solid var(--bs-line); }
.bs-table tr:last-child td { border-bottom: none; }
.bs-table tbody tr { transition: background .15s; }
.bs-table tbody tr:hover { background: var(--bs-surface-2); }
.bs-table .num { text-align: right; }

.bs-tabs { display: inline-flex; gap: 3px; padding: 4px; background: var(--bs-surface-2); border-radius: 14px; }
.bs-tab { border: 0; background: transparent; color: var(--bs-text-2); font-weight: 600; padding: 6px 14px; border-radius: 10px; cursor: pointer; transition: background .26s var(--bs-out), box-shadow .26s var(--bs-out), color .15s; }
.bs-tab:hover { color: var(--bs-text); }
.bs-tab.active { background: var(--bs-surface); color: var(--bs-text); box-shadow: var(--bs-shadow-sm),0 0 0 1px var(--bs-line); }

.bs-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
.bs-list-item { display: flex; align-items: center; gap: 12px; padding: 12px 15px; background: var(--bs-surface); border: 1px solid var(--bs-line); border-radius: var(--bs-radius); transition: transform .26s var(--bs-spring), box-shadow .26s var(--bs-out); }
.bs-list-item:hover { box-shadow: var(--bs-shadow); transform: translateY(-1px); }
.bs-avatar { display: inline-grid; place-items: center; width: 32px; height: 32px; border-radius: 50%; background: var(--c-soft, var(--bs-sage-soft)); color: var(--c, var(--bs-sage)); font: 700 14px/1 var(--bs-font-serif); flex: none; }
.bs-progress { height: 8px; border-radius: 999px; background: var(--bs-surface-3); overflow: hidden; }
.bs-progress > i { display: block; height: 100%; border-radius: inherit; background: var(--c, var(--bs-sage)); transition: width .6s var(--bs-spring); }
.bs-divider { border: 0; border-top: 1px solid var(--bs-line); margin: 18px 0; }
.bs-empty { text-align: center; color: var(--bs-muted); padding: 36px 16px; background: var(--bs-surface-2); border-radius: var(--bs-radius-lg); }
.bs-empty strong { display: block; color: var(--bs-text); font: 600 18px/1.3 var(--bs-font-serif); margin-bottom: 4px; }
.bs-callout { padding: 13px 16px; border-radius: var(--bs-radius); background: var(--bs-sky-soft); color: var(--bs-text); }
.bs-callout.warning { background: var(--bs-honey-soft); } .bs-callout.danger { background: var(--bs-danger-soft); } .bs-callout.success { background: var(--bs-sage-soft); }
.bs-skeleton { border-radius: 10px; background: var(--bs-surface-2); animation: bs-breathe 1.4s ease-in-out infinite alternate; }

@keyframes bs-settle { from { opacity: 0; transform: translateY(10px) scale(.985); } to { opacity: 1; transform: none; } }
@keyframes bs-pop { from { opacity: 0; transform: translateY(6px) scale(.96); } to { opacity: 1; transform: none; } }
@keyframes bs-breathe { to { opacity: .5; } }
.bs-settle, .bs-rise, .bs-fade-in { animation: bs-settle .45s var(--bs-out) backwards; }
.bs-pop { animation: bs-pop .38s var(--bs-spring) backwards; }
.bs-stagger > * { animation: bs-settle .5s var(--bs-out) backwards; }
.bs-stagger > *:nth-child(2) { animation-delay: .06s; } .bs-stagger > *:nth-child(3) { animation-delay: .12s; }
.bs-stagger > *:nth-child(4) { animation-delay: .18s; } .bs-stagger > *:nth-child(5) { animation-delay: .24s; }
.bs-stagger > *:nth-child(n+6) { animation-delay: .3s; }
@media (prefers-reduced-motion: reduce) { *,*::before,*::after { animation-duration: 1ms !important; transition-duration: 1ms !important; } }
`;
