/**
 * Beseem's design kit, injected at the top of every canvas so views built by the AI look
 * like the app: the same tokens (light and dark), a base, and a few components. The AI's
 * own styles come after and can override anything. Documented for the AI in
 * crates/beseem-server/src/prompt.rs (CANVAS_DESIGN_DOC): keep both in sync.
 */
export const CANVAS_THEME_CSS = `
:root {
  --bs-bg: #ffffff; --bs-surface: #ffffff; --bs-surface-2: #f4f4f7; --bs-surface-3: #ebebf0;
  --bs-border: rgba(20,20,40,.09); --bs-border-strong: rgba(20,20,40,.16);
  --bs-text: #16161d; --bs-text-2: #3d3d4a; --bs-muted: #71717f;
  --bs-primary: #6352f5; --bs-primary-2: #9a5cf2; --bs-primary-soft: rgba(99,82,245,.1); --bs-on-primary: #fff;
  --bs-gradient: linear-gradient(135deg,#6d5efc 0%,#a25ff0 100%);
  --bs-success: #17915a; --bs-success-soft: rgba(23,145,90,.11);
  --bs-warning: #b8740f; --bs-warning-soft: rgba(205,138,30,.13);
  --bs-danger: #d64045; --bs-danger-soft: rgba(214,64,69,.1);
  --bs-info: #2f7de1; --bs-info-soft: rgba(47,125,225,.1);
  --bs-radius-sm: 8px; --bs-radius: 12px; --bs-radius-lg: 18px;
  --bs-shadow-sm: 0 1px 2px rgba(16,16,40,.05); --bs-shadow: 0 1px 2px rgba(16,16,40,.04),0 6px 20px -4px rgba(16,16,40,.09);
  --bs-shadow-lg: 0 2px 6px rgba(16,16,40,.05),0 24px 60px -12px rgba(16,16,40,.22);
  --bs-font: "Inter Variable","Inter","Segoe UI Variable Text","Segoe UI",system-ui,-apple-system,Roboto,sans-serif;
  --bs-mono: ui-monospace,"Cascadia Code",Consolas,monospace;
  --bs-ease: cubic-bezier(.22,1,.36,1);
  color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bs-bg: #15151c; --bs-surface: #1c1c25; --bs-surface-2: #22222c; --bs-surface-3: #2a2a36;
    --bs-border: rgba(255,255,255,.08); --bs-border-strong: rgba(255,255,255,.15);
    --bs-text: #ededf3; --bs-text-2: #c9c9d4; --bs-muted: #8f8f9e;
    --bs-primary: #8a7dff; --bs-primary-2: #b67cff; --bs-primary-soft: rgba(138,125,255,.14);
    --bs-success: #4fd197; --bs-success-soft: rgba(79,209,151,.13);
    --bs-warning: #f0b35a; --bs-warning-soft: rgba(240,179,90,.14);
    --bs-danger: #ff6b6f; --bs-danger-soft: rgba(255,107,111,.13);
    --bs-info: #6aa8ff; --bs-info-soft: rgba(106,168,255,.13);
    --bs-shadow-sm: 0 1px 2px rgba(0,0,0,.4); --bs-shadow: 0 1px 2px rgba(0,0,0,.35),0 8px 24px -6px rgba(0,0,0,.5);
    --bs-shadow-lg: 0 2px 8px rgba(0,0,0,.4),0 28px 70px -12px rgba(0,0,0,.7);
    color-scheme: dark;
  }
}
*,*::before,*::after { box-sizing: border-box; }
html,body { margin: 0; }
body { background: var(--bs-bg); color: var(--bs-text); font: 14px/1.5 var(--bs-font); -webkit-font-smoothing: antialiased; }
h1,h2,h3,h4 { margin: 0 0 .4em; letter-spacing: -.02em; line-height: 1.25; }
h1 { font-size: 24px; font-weight: 700; } h2 { font-size: 18px; font-weight: 650; } h3 { font-size: 15px; font-weight: 620; }
p { margin: 0 0 .6em; }
a { color: var(--bs-primary); }
button,input,select,textarea { font: inherit; color: inherit; }
::selection { background: var(--bs-primary-soft); }
:focus-visible { outline: 2px solid var(--bs-primary); outline-offset: 2px; }
* { scrollbar-width: thin; scrollbar-color: var(--bs-surface-3) transparent; }

.bs-page { max-width: 1120px; margin: 0 auto; padding: 28px clamp(16px,4vw,36px) 40px; }
.bs-header { display: flex; align-items: flex-end; justify-content: space-between; gap: 16px; flex-wrap: wrap; margin-bottom: 20px; }
.bs-title { font-size: 26px; font-weight: 700; letter-spacing: -.03em; margin: 0; }
.bs-subtitle { color: var(--bs-muted); margin: 4px 0 0; }
.bs-stack { display: flex; flex-direction: column; gap: 12px; }
.bs-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.bs-spacer { flex: 1; }
.bs-grid { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill,minmax(240px,1fr)); }
.bs-muted { color: var(--bs-muted); }
.bs-small { font-size: 12.5px; }

.bs-card { background: var(--bs-surface); border: 1px solid var(--bs-border); border-radius: var(--bs-radius-lg); padding: 18px; box-shadow: var(--bs-shadow-sm); transition: border-color .2s var(--bs-ease), box-shadow .2s var(--bs-ease), transform .2s var(--bs-ease); }
.bs-card.interactive { cursor: pointer; }
.bs-card.interactive:hover { border-color: var(--bs-border-strong); box-shadow: var(--bs-shadow); transform: translateY(-1px); }
.bs-card-title { font-weight: 620; margin: 0 0 8px; display: flex; align-items: center; gap: 8px; }

.bs-stat { background: var(--bs-surface); border: 1px solid var(--bs-border); border-radius: var(--bs-radius-lg); padding: 16px 18px; box-shadow: var(--bs-shadow-sm); }
.bs-stat-label { color: var(--bs-muted); font-size: 12.5px; font-weight: 560; }
.bs-stat-value { font-size: 28px; font-weight: 700; letter-spacing: -.03em; margin-top: 4px; font-variant-numeric: tabular-nums; }
.bs-stat-trend { font-size: 12.5px; font-weight: 600; margin-top: 2px; }
.bs-stat-trend.up { color: var(--bs-success); } .bs-stat-trend.down { color: var(--bs-danger); }

.bs-btn { display: inline-flex; align-items: center; justify-content: center; gap: 7px; height: 34px; padding: 0 13px; border: 1px solid var(--bs-border); border-radius: 10px; background: var(--bs-surface); color: var(--bs-text); font-weight: 540; cursor: pointer; white-space: nowrap; box-shadow: var(--bs-shadow-sm); transition: background .14s var(--bs-ease), border-color .14s, transform .14s var(--bs-ease), filter .14s; }
.bs-btn:hover:not(:disabled) { background: var(--bs-surface-2); border-color: var(--bs-border-strong); }
.bs-btn:active:not(:disabled) { transform: scale(.97); }
.bs-btn:disabled { opacity: .5; cursor: default; }
.bs-btn-primary { background: var(--bs-gradient); border-color: transparent; color: var(--bs-on-primary); box-shadow: 0 6px 16px -6px rgba(99,82,245,.6); }
.bs-btn-primary:hover:not(:disabled) { background: var(--bs-gradient); border-color: transparent; filter: brightness(1.08); }
.bs-btn-ghost { background: transparent; border-color: transparent; box-shadow: none; color: var(--bs-muted); }
.bs-btn-ghost:hover:not(:disabled) { color: var(--bs-text); }
.bs-btn-danger { color: var(--bs-danger); }
.bs-btn-sm { height: 28px; padding: 0 10px; font-size: 12.5px; border-radius: 8px; }

.bs-input,.bs-select,.bs-textarea { width: 100%; border: 1px solid var(--bs-border); background: var(--bs-surface); color: var(--bs-text); border-radius: 10px; padding: 8px 11px; transition: border-color .14s, box-shadow .14s; }
.bs-input:hover,.bs-select:hover,.bs-textarea:hover { border-color: var(--bs-border-strong); }
.bs-input:focus,.bs-select:focus,.bs-textarea:focus { outline: none; border-color: var(--bs-primary); box-shadow: 0 0 0 4px var(--bs-primary-soft); }
.bs-label { display: flex; flex-direction: column; gap: 5px; font-size: 12.5px; font-weight: 560; color: var(--bs-text-2); }
input[type=checkbox],input[type=radio] { accent-color: var(--bs-primary); }

.bs-badge { display: inline-flex; align-items: center; gap: 5px; border-radius: 999px; padding: 2px 9px; font-size: 11.5px; font-weight: 620; background: var(--bs-surface-2); color: var(--bs-text-2); white-space: nowrap; }
.bs-badge.primary { background: var(--bs-primary-soft); color: var(--bs-primary); }
.bs-badge.success { background: var(--bs-success-soft); color: var(--bs-success); }
.bs-badge.warning { background: var(--bs-warning-soft); color: var(--bs-warning); }
.bs-badge.danger { background: var(--bs-danger-soft); color: var(--bs-danger); }
.bs-badge.info { background: var(--bs-info-soft); color: var(--bs-info); }

.bs-table-wrap { overflow: auto; border: 1px solid var(--bs-border); border-radius: var(--bs-radius-lg); background: var(--bs-surface); box-shadow: var(--bs-shadow-sm); }
.bs-table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
.bs-table th { text-align: left; font-size: 12px; font-weight: 620; color: var(--bs-muted); padding: 10px 14px; border-bottom: 1px solid var(--bs-border); background: var(--bs-surface-2); position: sticky; top: 0; }
.bs-table td { padding: 10px 14px; border-bottom: 1px solid var(--bs-border); }
.bs-table tr:last-child td { border-bottom: none; }
.bs-table tbody tr { transition: background .12s; }
.bs-table tbody tr:hover { background: var(--bs-surface-2); }
.bs-table .num { text-align: right; }

.bs-tabs { display: inline-flex; gap: 2px; padding: 3px; background: var(--bs-surface-2); border-radius: 12px; }
.bs-tab { border: 0; background: transparent; color: var(--bs-muted); font-weight: 560; padding: 6px 13px; border-radius: 9px; cursor: pointer; transition: background .2s var(--bs-ease), color .14s; }
.bs-tab:hover { color: var(--bs-text); }
.bs-tab.active { background: var(--bs-surface); color: var(--bs-text); box-shadow: var(--bs-shadow-sm),0 0 0 1px var(--bs-border); }

.bs-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
.bs-list-item { display: flex; align-items: center; gap: 12px; padding: 11px 14px; background: var(--bs-surface); border: 1px solid var(--bs-border); border-radius: var(--bs-radius); transition: border-color .14s, background .14s; }
.bs-list-item:hover { border-color: var(--bs-border-strong); }
.bs-avatar { display: inline-grid; place-items: center; width: 30px; height: 30px; border-radius: 9px; background: var(--bs-primary-soft); color: var(--bs-primary); font-weight: 700; font-size: 13px; flex: none; }
.bs-progress { height: 8px; border-radius: 99px; background: var(--bs-surface-3); overflow: hidden; }
.bs-progress > i { display: block; height: 100%; border-radius: inherit; background: var(--bs-gradient); transition: width .4s var(--bs-ease); }
.bs-divider { border: 0; border-top: 1px solid var(--bs-border); margin: 16px 0; }
.bs-empty { text-align: center; color: var(--bs-muted); padding: 36px 16px; border: 1px dashed var(--bs-border-strong); border-radius: var(--bs-radius-lg); }
.bs-empty strong { display: block; color: var(--bs-text); font-size: 15px; margin-bottom: 4px; }
.bs-callout { padding: 12px 14px; border-radius: var(--bs-radius); background: var(--bs-primary-soft); color: var(--bs-text-2); }
.bs-callout.warning { background: var(--bs-warning-soft); } .bs-callout.danger { background: var(--bs-danger-soft); } .bs-callout.success { background: var(--bs-success-soft); }
.bs-skeleton { border-radius: 8px; background: linear-gradient(90deg,var(--bs-surface-2) 0%,var(--bs-surface-3) 40%,var(--bs-surface-2) 80%); background-size: 200% 100%; animation: bs-shimmer 1.6s linear infinite; }

@keyframes bs-fade-in { from { opacity: 0; transform: translateY(6px); } to { opacity: 1; transform: none; } }
@keyframes bs-shimmer { from { background-position: 200% 0; } to { background-position: -200% 0; } }
.bs-fade-in { animation: bs-fade-in .35s var(--bs-ease) both; }
.bs-stagger > * { animation: bs-fade-in .4s var(--bs-ease) both; }
.bs-stagger > *:nth-child(2) { animation-delay: .04s; } .bs-stagger > *:nth-child(3) { animation-delay: .08s; }
.bs-stagger > *:nth-child(4) { animation-delay: .12s; } .bs-stagger > *:nth-child(5) { animation-delay: .16s; }
.bs-stagger > *:nth-child(n+6) { animation-delay: .2s; }
@media (prefers-reduced-motion: reduce) { *,*::before,*::after { animation-duration: 1ms !important; transition-duration: 1ms !important; } }
`;
