/**
 * Beseem's design kit, injected at the top of every canvas so views built by the AI look
 * like the app (see DESIGN.md): paper and ink, flat vivid colours, hard offset shadows,
 * Bricolage Grotesque titles and Instrument Sans text (fonts embedded by the host), light
 * and dark. The view's own styles come after and can override anything. Documented for
 * the AI in crates/beseem-server/src/prompt.rs (CANVAS_DESIGN_DOC): keep both in sync.
 */
export const CANVAS_THEME_CSS = `
:root {
  --bs-bg: #fffdf9; --bs-paper: #f4f0e8; --bs-surface: #fffdf9; --bs-surface-2: #f0ebe1; --bs-surface-3: #e5ddcf;
  --bs-text: #1a1814; --bs-text-2: #4a443b; --bs-muted: #857d6f;
  --bs-line: rgba(26,24,20,.13); --bs-line-strong: rgba(26,24,20,.3); --bs-outline: #1a1814; --bs-shadow-color: #1a1814;
  --bs-ink: #1a1814;
  --bs-tomato: #ff5a36; --bs-cobalt: #2f5bff; --bs-sun: #ffc21a; --bs-mint: #10b37e; --bs-pink: #ff6fae; --bs-teal: #0fa3b1;
  --bs-primary: var(--bs-tomato); --bs-on-color: #1a1814; --bs-marker: #ffc21a;
  --bs-success: #0e9a6c; --bs-success-soft: rgba(16,179,126,.15);
  --bs-warning: #b87300; --bs-warning-soft: rgba(255,194,26,.24);
  --bs-danger: #df3232; --bs-danger-soft: rgba(223,50,50,.12);
  --bs-info: #2f5bff; --bs-info-soft: rgba(47,91,255,.12);
  --bs-radius-sm: 8px; --bs-radius: 12px; --bs-radius-lg: 16px;
  --bs-hard-sm: 2px 2px 0 var(--bs-shadow-color); --bs-hard: 3px 3px 0 var(--bs-shadow-color); --bs-hard-lg: 5px 5px 0 var(--bs-shadow-color);
  --bs-font: "Instrument Sans Variable","Instrument Sans","Segoe UI",system-ui,sans-serif;
  --bs-font-display: "Bricolage Grotesque Variable","Bricolage Grotesque","Segoe UI",system-ui,sans-serif;
  --bs-mono: ui-monospace,"Cascadia Code",Consolas,monospace;
  --bs-spring: cubic-bezier(.34,1.56,.64,1); --bs-out: cubic-bezier(.22,1,.36,1);
  color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bs-bg: #1d1a16; --bs-paper: #14120f; --bs-surface: #1d1a16; --bs-surface-2: #27231e; --bs-surface-3: #332e27;
    --bs-text: #f3eee4; --bs-text-2: #d0c8b9; --bs-muted: #9d9586;
    --bs-line: rgba(243,238,228,.11); --bs-line-strong: rgba(243,238,228,.28); --bs-outline: rgba(243,238,228,.55); --bs-shadow-color: rgba(243,238,228,.16);
    --bs-tomato: #ff6a45; --bs-cobalt: #6d8bff; --bs-sun: #ffd23f; --bs-mint: #2ed69a; --bs-pink: #ff86bd; --bs-teal: #2bc6d2;
    --bs-on-color: #14120f; --bs-marker: rgba(255,210,63,.4);
    --bs-success: #2ed69a; --bs-success-soft: rgba(46,214,154,.15);
    --bs-warning: #ffd23f; --bs-warning-soft: rgba(255,210,63,.15);
    --bs-danger: #ff6b6b; --bs-danger-soft: rgba(255,107,107,.15);
    --bs-info: #6d8bff; --bs-info-soft: rgba(109,139,255,.15);
    color-scheme: dark;
  }
}
*,*::before,*::after { box-sizing: border-box; }
html,body { margin: 0; }
body { background: var(--bs-bg); color: var(--bs-text); font: 14.5px/1.5 var(--bs-font); -webkit-font-smoothing: antialiased; }
h1,h2,h3,h4 { margin: 0 0 .4em; font-family: var(--bs-font-display); letter-spacing: -.03em; line-height: 1.1; }
h1 { font-size: 30px; font-weight: 800; } h2 { font-size: 20px; font-weight: 750; } h3 { font-size: 15.5px; font-weight: 700; }
p { margin: 0 0 .6em; }
a { color: var(--bs-cobalt); font-weight: 600; text-underline-offset: 3px; }
button,input,select,textarea { font: inherit; color: inherit; }
::selection { background: var(--bs-marker); color: var(--bs-text); }
:focus-visible { outline: 2.5px solid var(--bs-cobalt); outline-offset: 2px; }
* { scrollbar-width: thin; scrollbar-color: var(--bs-surface-3) transparent; }

.bs-page { max-width: 1140px; margin: 0 auto; padding: 30px clamp(16px,4vw,40px) 44px; }
.bs-header { display: flex; align-items: flex-end; justify-content: space-between; gap: 16px; flex-wrap: wrap; margin-bottom: 22px; }
.bs-title { font: 800 clamp(26px,4vw,36px)/1.05 var(--bs-font-display); letter-spacing: -.04em; margin: 0; }
.bs-subtitle { color: var(--bs-text-2); margin: 6px 0 0; }
.bs-eyebrow { display: inline-flex; align-items: center; gap: 7px; font: 700 11.5px/1 var(--bs-font); letter-spacing: .08em; text-transform: uppercase; color: var(--bs-text-2); margin-bottom: 10px; }
.bs-eyebrow::before { content: ""; width: 9px; height: 9px; border-radius: 3px; background: var(--bs-tomato); border: 1.5px solid #1a1814; }
.bs-mark { background: linear-gradient(var(--bs-marker),var(--bs-marker)) no-repeat 0 88% / 100% 38%; padding: 0 .08em; animation: bs-marker .7s var(--bs-out) .2s both; }
.bs-stack { display: flex; flex-direction: column; gap: 12px; }
.bs-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.bs-spacer { flex: 1; }
.bs-grid { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill,minmax(230px,1fr)); }
.bs-muted { color: var(--bs-muted); }
.bs-small { font-size: 12.5px; }

.bs-card { background: var(--bs-surface); border: 1.5px solid var(--bs-line-strong); border-radius: var(--bs-radius-lg); padding: 18px; transition: transform .24s var(--bs-out), box-shadow .24s var(--bs-out), border-color .14s; }
.bs-card.strong { border-color: var(--bs-outline); box-shadow: var(--bs-hard); }
.bs-card.interactive { cursor: pointer; }
.bs-card.interactive:hover { border-color: var(--bs-outline); box-shadow: var(--bs-hard); transform: translate(-2px,-2px); }
.bs-card.interactive:active { transform: translate(1px,1px); box-shadow: 1px 1px 0 var(--bs-shadow-color); }
.bs-card-title { font: 700 15px/1.2 var(--bs-font-display); margin: 0 0 10px; display: flex; align-items: center; gap: 8px; }

.bs-stat { --c: var(--bs-sun); position: relative; background: var(--bs-surface); border: 1.5px solid var(--bs-outline); border-radius: var(--bs-radius-lg); padding: 16px 18px 16px 22px; box-shadow: var(--bs-hard); overflow: hidden; }
.bs-stat::before { content: ""; position: absolute; left: 0; top: 0; bottom: 0; width: 7px; background: var(--c); border-right: 1.5px solid var(--bs-outline); }
.bs-stat.tomato { --c: var(--bs-tomato); } .bs-stat.cobalt { --c: var(--bs-cobalt); } .bs-stat.mint { --c: var(--bs-mint); } .bs-stat.pink { --c: var(--bs-pink); } .bs-stat.teal { --c: var(--bs-teal); }
.bs-stat-label { color: var(--bs-text-2); font-size: 12.5px; font-weight: 650; }
.bs-stat-value { font: 800 32px/1.05 var(--bs-font-display); letter-spacing: -.04em; margin-top: 6px; font-variant-numeric: tabular-nums; }
.bs-stat-trend { font-size: 12.5px; font-weight: 700; margin-top: 4px; }
.bs-stat-trend.up { color: var(--bs-success); } .bs-stat-trend.down { color: var(--bs-danger); }

.bs-btn { display: inline-flex; align-items: center; justify-content: center; gap: 7px; height: 36px; padding: 0 14px; border: 1.5px solid var(--bs-outline); border-radius: 10px; background: var(--bs-surface); color: var(--bs-text); font-weight: 650; cursor: pointer; white-space: nowrap; box-shadow: var(--bs-hard-sm); transition: transform .13s var(--bs-out), box-shadow .13s var(--bs-out), background .13s; }
.bs-btn:hover:not(:disabled) { transform: translate(-1px,-1px); box-shadow: var(--bs-hard); }
.bs-btn:active:not(:disabled) { transform: translate(2px,2px); box-shadow: 0 0 0 var(--bs-shadow-color); }
.bs-btn:disabled { opacity: .45; cursor: default; }
.bs-btn-primary { background: var(--bs-tomato); color: #1a1814; border-color: #1a1814; box-shadow: 2px 2px 0 var(--bs-shadow-color); }
.bs-btn-primary:hover:not(:disabled) { box-shadow: 3px 3px 0 var(--bs-shadow-color); }
.bs-btn-secondary { background: var(--bs-sun); color: #1a1814; border-color: #1a1814; box-shadow: 2px 2px 0 var(--bs-shadow-color); }
.bs-btn-ghost { background: transparent; border-color: transparent; box-shadow: none; color: var(--bs-text-2); }
.bs-btn-ghost:hover:not(:disabled) { background: var(--bs-surface-2); transform: none; box-shadow: none; }
.bs-btn-danger { color: var(--bs-danger); }
.bs-btn-sm { height: 29px; padding: 0 10px; font-size: 12.5px; border-radius: 8px; }

.bs-input,.bs-select,.bs-textarea { width: 100%; border: 1.5px solid var(--bs-line-strong); background: var(--bs-surface); color: var(--bs-text); border-radius: 10px; padding: 8px 11px; transition: border-color .13s, box-shadow .13s var(--bs-out); }
.bs-input:hover,.bs-select:hover,.bs-textarea:hover { border-color: var(--bs-outline); }
.bs-input:focus,.bs-select:focus,.bs-textarea:focus { outline: none; border-color: var(--bs-outline); box-shadow: 3px 3px 0 var(--bs-cobalt); }
.bs-label { display: flex; flex-direction: column; gap: 5px; font-size: 12.5px; font-weight: 650; color: var(--bs-text-2); }
input[type=checkbox],input[type=radio] { accent-color: var(--bs-tomato); }

.bs-badge { display: inline-flex; align-items: center; gap: 5px; border-radius: 6px; padding: 1px 8px; font-size: 11.5px; font-weight: 700; background: var(--bs-surface-2); color: var(--bs-text-2); white-space: nowrap; }
.bs-badge.primary { background: var(--bs-tomato); color: #1a1814; }
.bs-badge.success { background: var(--bs-success-soft); color: var(--bs-success); }
.bs-badge.warning { background: var(--bs-warning-soft); color: var(--bs-warning); }
.bs-badge.danger { background: var(--bs-danger-soft); color: var(--bs-danger); }
.bs-badge.info { background: var(--bs-info-soft); color: var(--bs-info); }
.bs-dot { display: inline-block; width: 9px; height: 9px; border-radius: 3px; border: 1.5px solid #1a1814; background: var(--c, var(--bs-sun)); }

.bs-table-wrap { overflow: auto; border: 1.5px solid var(--bs-outline); border-radius: var(--bs-radius-lg); background: var(--bs-surface); box-shadow: var(--bs-hard); }
.bs-table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
.bs-table th { text-align: left; font-size: 11.5px; font-weight: 700; letter-spacing: .06em; text-transform: uppercase; color: var(--bs-text-2); padding: 11px 14px; border-bottom: 1.5px solid var(--bs-outline); background: var(--bs-surface-2); position: sticky; top: 0; }
.bs-table td { padding: 10px 14px; border-bottom: 1px solid var(--bs-line); }
.bs-table tr:last-child td { border-bottom: none; }
.bs-table tbody tr { transition: background .12s; }
.bs-table tbody tr:hover { background: var(--bs-surface-2); }
.bs-table .num { text-align: right; }

.bs-tabs { display: inline-flex; gap: 4px; padding: 2px 4px 5px 2px; }
.bs-tab { border: 1.5px solid transparent; background: transparent; color: var(--bs-text-2); font-weight: 650; padding: 6px 13px; border-radius: 10px; cursor: pointer; transition: background .13s, transform .13s var(--bs-out); }
.bs-tab:hover { background: var(--bs-surface-2); color: var(--bs-text); }
.bs-tab.active { background: var(--bs-sun); color: #1a1814; border-color: #1a1814; box-shadow: 2px 2px 0 var(--bs-shadow-color); }

.bs-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
.bs-list-item { display: flex; align-items: center; gap: 12px; padding: 11px 14px; background: var(--bs-surface); border: 1.5px solid var(--bs-line-strong); border-radius: var(--bs-radius); transition: transform .2s var(--bs-out), box-shadow .2s var(--bs-out), border-color .13s; }
.bs-list-item:hover { border-color: var(--bs-outline); box-shadow: var(--bs-hard-sm); transform: translate(-1px,-1px); }
.bs-avatar { display: inline-grid; place-items: center; width: 30px; height: 30px; border-radius: 8px; background: var(--c, var(--bs-sun)); color: #1a1814; border: 1.5px solid #1a1814; font: 800 13px/1 var(--bs-font-display); flex: none; }
.bs-progress { height: 10px; border-radius: 5px; background: var(--bs-surface-2); border: 1.5px solid var(--bs-outline); overflow: hidden; }
.bs-progress > i { display: block; height: 100%; background: var(--c, var(--bs-mint)); border-right: 1.5px solid var(--bs-outline); transition: width .5s var(--bs-spring); }
.bs-divider { border: 0; border-top: 1.5px dashed var(--bs-line); margin: 18px 0; }
.bs-empty { text-align: center; color: var(--bs-muted); padding: 36px 16px; border: 1.5px dashed var(--bs-line-strong); border-radius: var(--bs-radius-lg); }
.bs-empty strong { display: block; color: var(--bs-text); font: 700 17px/1.3 var(--bs-font-display); margin-bottom: 4px; }
.bs-callout { padding: 12px 14px; border-radius: var(--bs-radius-sm); background: var(--bs-surface-2); border-left: 4px solid var(--bs-cobalt); color: var(--bs-text-2); }
.bs-callout.warning { border-left-color: var(--bs-sun); background: var(--bs-warning-soft); } .bs-callout.danger { border-left-color: var(--bs-danger); background: var(--bs-danger-soft); } .bs-callout.success { border-left-color: var(--bs-mint); background: var(--bs-success-soft); }
.bs-skeleton { border-radius: 8px; background: var(--bs-surface-2); animation: bs-blink 1.1s ease-in-out infinite alternate; }

@keyframes bs-rise { from { opacity: 0; transform: translateY(10px); } to { opacity: 1; transform: none; } }
@keyframes bs-pop { from { opacity: 0; transform: translateY(8px) scale(.96) rotate(-.6deg); } to { opacity: 1; transform: none; } }
@keyframes bs-marker { from { background-size: 0% 38%; } to { background-size: 100% 38%; } }
@keyframes bs-blink { to { opacity: .45; } }
.bs-rise, .bs-fade-in { animation: bs-rise .4s var(--bs-out) both; }
.bs-pop { animation: bs-pop .36s var(--bs-spring) both; }
.bs-stagger > * { animation: bs-rise .45s var(--bs-out) both; }
.bs-stagger > *:nth-child(2) { animation-delay: .05s; } .bs-stagger > *:nth-child(3) { animation-delay: .1s; }
.bs-stagger > *:nth-child(4) { animation-delay: .15s; } .bs-stagger > *:nth-child(5) { animation-delay: .2s; }
.bs-stagger > *:nth-child(n+6) { animation-delay: .25s; }
@media (prefers-reduced-motion: reduce) { *,*::before,*::after { animation-duration: 1ms !important; transition-duration: 1ms !important; } }
`;
