// THE CHAT'S RENDERER (`ai_chat.tools`): the conversation, drawn in the chat's frame. A plain
// ES module the page mounts (`export function mount(ctx)`, no imports, no build): its DOM lives
// in the frame's shadow root (`ctx.root`), inside `ctx.body`. It reads the chat's plain
// `reflect` (`ctx.agent.reflect`) and reaches the chat otherwise only by the chat's own
// verbs (`ctx.agent.call`): history, rows, status, send, stop, context_clear, and
// the questions it asked the person (inquiries), which the
// chat sends on to `user` as itself. The person's answer is the page's own call on `user`
// (`ctx.page.answer`), never the chat's. It hears the chat's events with `ctx.agent.on`.
// An embedded agent's card is that agent's own renderer, mounted by the page (`ctx.page.mount`).
// What the view holds (queued sends, phase, cursors, following, the draft) is the page's model for
// this agent (`ctx.page.keep`, built by chat_state.js): it outlives the view; this text only draws it.

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%;container-type:inline-size}
.view{height:100%;margin:0}
.view{--pad:max(24px, calc((100% - 780px) / 2));display:flex;flex-direction:column;min-height:0;overflow:hidden;background:transparent;color:var(--fc-color-text-primary);font:14px/1.5 var(--fc-font-family-sans)}
button{font:inherit;color:inherit;cursor:pointer}
button:focus-visible,input:focus-visible,textarea:focus-visible,summary:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:2px}
.head{flex:none;display:flex;flex-wrap:wrap;align-items:center;gap:8px 14px;padding:14px var(--pad);border-bottom:1px solid var(--fc-color-line-button)}
.avatar{position:relative;flex:none;width:44px;height:44px;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-well);color:var(--fc-color-text-muted);display:flex;align-items:center;justify-content:center}
.avatar .face{display:block;width:28px;height:auto}
.badge{position:absolute;right:-5px;bottom:-5px;width:18px;height:18px;border-radius:var(--fc-radius-pill);box-shadow:0 0 0 2px var(--fc-color-surface-raised);background:var(--fc-color-text-subtle);color:var(--fc-color-accent-on);font:700 11px/18px var(--fc-font-family-sans);text-align:center}
.badge[hidden]{display:none}
.badge[data-state=asks]{background:var(--fc-color-status-warn)}
.badge[data-state=failed]{background:var(--fc-color-status-error)}
.badge[data-state=done]{background:var(--fc-color-status-ok)}
.badge[data-state=working]{background:transparent;border:2px solid var(--fc-color-line-strong);border-top-color:var(--fc-color-accent-base);animation:spin 900ms linear infinite}
.titles{flex:1 1 160px;min-width:0;display:flex;flex-direction:column;gap:3px}
.titles .line{display:flex;flex-wrap:wrap;align-items:center;gap:6px 10px}
.head .name{margin:0;font-size:18px;font-weight:600;letter-spacing:-.01em;line-height:1.3}
.state{font-size:11px;font-weight:600;line-height:18px;padding:0 8px;border-radius:var(--fc-radius-pill);color:var(--fc-color-text-muted);background:var(--fc-color-surface-well);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.state[hidden]{display:none}
.cost{font-size:11px;line-height:18px;color:var(--fc-color-text-subtle);font-variant-numeric:tabular-nums}
.cost[hidden]{display:none}
.who .pass-cost{font-size:10px;color:var(--fc-color-text-subtle);font-variant-numeric:tabular-nums}
.state[data-state=asks]{color:var(--fc-color-status-warn);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line)}
.state[data-state=failed]{color:var(--fc-color-status-error);background:var(--fc-color-status-error-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-error-line)}
.head .stop{height:36px;padding:0 14px;border:1px solid var(--fc-color-status-error-line);border-radius:var(--fc-radius-card);background:var(--fc-color-status-error-surface);color:var(--fc-color-status-error);font-weight:600}
.head .stop[hidden]{display:none}
.dialog{flex:1 1 0;min-height:0;overflow-y:auto;overscroll-behavior:contain;display:flex;flex-direction:column;gap:14px;padding:16px var(--pad) 18px;line-height:1.55}
.who{display:flex;flex-direction:column;gap:3px;max-width:85%;min-width:0}
.who.user{align-self:flex-end;align-items:flex-end}
.who.assistant{align-self:flex-start;align-items:flex-start}
.meta{font:11px/1.4 var(--fc-font-family-mono);color:var(--fc-color-text-subtle)}
.earlier{align-self:center;height:28px;padding:0 12px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-subtle);font-size:12px}
.earlier[hidden]{display:none}
.earlier:disabled{opacity:.5;cursor:default}
.msg{padding:8px 12px;border-radius:var(--fc-radius-bubble);white-space:pre-wrap;overflow-wrap:anywhere;max-width:100%;min-width:0;box-sizing:border-box;box-shadow:var(--fc-shadow-bubble);background:var(--fc-color-surface-bubble)}
.msg code{font:12px var(--fc-font-family-mono);padding:1px 5px;border-radius:var(--fc-radius-chip);background:var(--fc-color-surface-well)}
.who.user .msg{background:var(--fc-color-surface-bubble-user)}
.who.muted{align-self:flex-start;align-items:flex-start}
.who.muted .msg{background:var(--fc-color-surface-well);color:var(--fc-color-text-muted);box-shadow:none;font:12px/1.45 var(--fc-font-family-mono)}
.msg.not-sent{opacity:.5;text-decoration:line-through}
.who.queued{max-width:100%;opacity:.6;font-style:italic}
.live-status{align-self:flex-start;font-size:12px;font-style:italic;color:var(--fc-color-text-muted);animation:pulse var(--fc-duration-think) var(--fc-easing-in-out) infinite}
.live-status[hidden]{display:none}
.down{flex:none;align-self:center;height:28px;margin:4px 0;padding:0 14px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-subtle);font-size:12px}
.down[hidden]{display:none}
.queue{flex:none;display:flex;flex-direction:column;gap:6px;padding:0 var(--pad)}
.queue:empty{display:none}
.notice{align-self:center;max-width:92%;padding:3px 10px;border-radius:var(--fc-radius-pill);font-size:12px;color:var(--fc-color-text-muted);background:var(--fc-color-surface-well);text-align:center;white-space:pre-wrap;overflow-wrap:anywhere}
.notice.warn{color:var(--fc-color-status-warn);background:var(--fc-color-status-warn-surface)}
.notice.error{color:var(--fc-color-status-error);box-shadow:inset 0 0 0 1px var(--fc-color-status-error)}
.notice.report{align-self:stretch;text-align:left;border-radius:var(--fc-radius-card);font:11.5px/1.45 var(--fc-font-family-mono)}
details.tools,details.think{align-self:flex-start;width:85%;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-code);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);font-size:12px}
details.tools>summary,details.think>summary{display:flex;align-items:center;gap:8px;min-height:34px;padding:0 12px;cursor:pointer;list-style:none;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}
details.tools>summary::-webkit-details-marker,details.think>summary::-webkit-details-marker{display:none}
details.tools>summary::before,details.think>summary::before{content:"";flex:none;width:6px;height:6px;margin:0 3px 0 1px;border-right:1.5px solid var(--fc-color-text-subtle);border-bottom:1.5px solid var(--fc-color-text-subtle);transform:rotate(45deg);transition:transform 120ms var(--fc-easing-in-out)}
details.tools:not([open])>summary::before,details.think:not([open])>summary::before{transform:rotate(-45deg)}
details.tools .n{font-weight:500;flex:none}
details.tools .verbs{flex:1;min-width:0;font-family:var(--fc-font-family-mono);color:var(--fc-color-text-subtle);overflow:hidden;text-overflow:ellipsis}
details.think>summary{font-style:italic;color:var(--fc-color-text-muted)}
details.think.live>summary{animation:pulse var(--fc-duration-think) var(--fc-easing-in-out) infinite}
.think .body{padding:0 12px 10px;white-space:pre-wrap;overflow-wrap:anywhere;color:var(--fc-color-text-muted);max-height:320px;overflow:auto}
.call{padding:6px 12px;border-top:1px solid var(--fc-color-line-faint);overflow-wrap:anywhere}
.call .ct{font:12px var(--fc-font-family-mono);color:var(--fc-color-text-cool)}
.call .ct.run::after{content:" …";animation:pulse var(--fc-duration-pulse) var(--fc-easing-in-out) infinite}
.call pre{margin:4px 0 0;padding:6px 8px;border-radius:var(--fc-radius-chip);background:var(--fc-color-surface-well);font:11.5px/1.45 var(--fc-font-family-mono);color:var(--fc-color-text-code);white-space:pre-wrap;word-break:break-all}
.call .more{margin:4px 0 0;height:24px;padding:0 10px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-subtle);font-size:11.5px}
.card{align-self:stretch;display:flex;flex-direction:column;gap:8px;padding:8px 12px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);box-shadow:inset 0 0 0 1px var(--fc-color-line-faint)}
.card .ch{display:flex;align-items:center;gap:8px}
.card .cb{max-height:1200px;overflow:auto}
.card .k{font:600 10.5px var(--fc-font-family-mono);letter-spacing:.1em;text-transform:uppercase;color:var(--fc-color-text-subtle)}
.card .id{font:12px var(--fc-font-family-mono)}
.inq{align-self:stretch;display:flex;flex-direction:column;gap:12px;padding:16px;border-radius:var(--fc-radius-bubble);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line)}
.inq .k{font:600 11px var(--fc-font-family-mono);letter-spacing:.5px;text-transform:uppercase;color:var(--fc-color-status-warn)}
.inq .q{font-size:15px;line-height:1.4;font-weight:600;white-space:pre-wrap;overflow-wrap:anywhere}
.inq .row{display:flex;flex-wrap:wrap;gap:8px;align-items:center}
.inq button{min-height:40px;padding:0 14px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);font-size:13px;font-weight:500}
.inq button.primary{background:var(--fc-color-status-warn);border-color:var(--fc-color-status-warn);color:var(--fc-color-status-warn-on);font-weight:600}
.inq .free{flex:1 1 100%;display:flex;align-items:center;gap:6px;min-width:0;padding:4px 4px 4px 12px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised)}
.inq .free:focus-within{box-shadow:var(--fc-shadow-focus)}
.inq .free input[type=text]{flex:1;min-width:0;height:32px;padding:0;border:0;outline:none;background:transparent;font:inherit;color:inherit}
.inq .free button{min-height:32px;padding:0 12px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-control);background:var(--fc-color-surface-raised);font-weight:500}
.inq .st{font-size:12px;color:var(--fc-color-status-warn-muted)}
.inq.answered{opacity:.75}
.foot{flex:none;display:flex;align-items:center;justify-content:space-between;gap:10px;min-height:28px;padding:2px var(--pad);font:11px var(--fc-font-family-mono);color:var(--fc-color-text-subtle)}
.foot .clear{border:0;background:transparent;color:var(--fc-color-text-subtle);padding:2px 8px;border-radius:var(--fc-radius-control)}
.foot .clear:hover{background:var(--fc-color-surface-button)}
.input{flex:none;padding:0 var(--pad) 16px}
.field{display:flex;align-items:flex-end;gap:8px;padding:4px;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-field);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.field:focus-within{box-shadow:var(--fc-shadow-focus)}
.field textarea{flex:1;min-width:0;min-height:36px;max-height:140px;resize:none;padding:8px 8px;border:0;outline:none;background:transparent;font:inherit;color:inherit}
.field .send{flex:none;height:36px;padding:0 16px;border:0;border-radius:var(--fc-radius-card);background:var(--fc-color-accent-deep);color:var(--fc-color-accent-on);font-weight:600}
.field .sendnow{flex:none;height:36px;padding:0 12px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);font-weight:600}
.field .sendnow[hidden]{display:none}
.field .send:hover{background:var(--fc-color-accent-deep-hover)}
@keyframes pulse{0%,100%{opacity:1}50%{opacity:.45}}
@keyframes spin{to{transform:rotate(360deg)}}
@container (max-width:520px){
.view{--pad:16px;font-size:15px}
.head{flex-wrap:nowrap;gap:12px;padding:10px 12px 10px 16px}
.avatar{width:38px;height:38px}
.avatar .face{width:24px}
.badge{width:16px;height:16px;line-height:16px;right:-4px;bottom:-4px}
.titles{flex:1 1 0;gap:0}
.titles .line{flex-direction:column;align-items:flex-start;gap:0}
.head .name{font-size:16px;line-height:1.3;max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.state{padding:0;font-size:13px;font-weight:400;line-height:1.3;background:none;box-shadow:none!important}
.state[data-state=asks]{background:none}
.state[data-state=failed]{background:none}
.head .stop{height:36px}
.field .send{width:44px;height:44px;padding:0;font-size:0}
.field .send::before{content:"↑";font-size:22px;line-height:1}
.field textarea{min-height:44px;font-size:16px}
details.tools>summary,details.think>summary{min-height:40px}
.inq .q{font-size:16px}
.inq .row{flex-direction:column;flex-wrap:nowrap;align-items:stretch}
.inq .free{flex:none}
.inq button{min-height:44px;text-align:left}
.inq .row>button{display:flex;align-items:center;justify-content:space-between;gap:10px}
.inq .row>button::after{content:"›";color:var(--fc-color-text-subtle);font-size:18px}
.inq .row>button.primary::after{color:inherit}
.inq .free{padding:4px 4px 4px 12px}
.inq .free input[type=text]{height:44px;font-size:16px}
.inq .free button{min-height:44px;text-align:center}
}
@media (prefers-reduced-motion:reduce){*{animation:none!important}}
`;

// THE PARTS this renderer draws (`data-part`, #921): what the e2e driver addresses. A bubble is
// `msg:user` or `msg:assistant`; a run of tool calls is `tools` (its title `tools-name`, its verbs
// `tools-verbs`, each call `tool-call`, each text it shows `tool-text`, the button for its lines past the first 20 `tool-more`); a thinking box is `think`
// (`aria-busy` while open) with `think-body`; an inquiry card is `inquiry` (`data-state` open or
// answered) with `inquiry-question`, `inquiry-option` and `inquiry-status`.
var PARTS = ["card", "dialog", "msg:", "tools", "tools-name", "tools-verbs", "tool-call", "tool-text", "tool-more", "think", "think-body", "inquiry", "inquiry-question", "inquiry-option", "inquiry-answer", "inquiry-status", "code", "state", "cost", "pass-cost", "badge", "name", "stop", "earlier", "text", "send", "send-now", "clear", "live-status", "down"];
var MARKUP = `
<div class="head">
<div class="avatar" aria-hidden="true"><img class="face" alt="" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACoAAAAwCAMAAABQUBiUAAABk2lDQ1BJQ0MgUHJvZmlsZQAAeJx9kc0rRGEUhx8zRD6yQFlY3AUWQkKyZCykqGlQvhbu3PlSM3fe7oykLJWtosTG18LWCksLW6WUj5I/QFbERrrOO5dmEKdO5+n3vr9zzz0v+E5MpZLFHZCys05oMGBMTE4ZpQ9U4KeOElpMK6P6g8FhJL7q93i9okjXyzbd6/f5v1EViWYsKDKE+yzlZIVnhYMLWaX5ULjWkaGEzzTHPb7RHPb4MXdnLDQAPt3TsBJmRFj3bLUSTkpYz90YSUW0rjy2Na9rDhd44wWcSs5bn3PqP6yM2uOj+r5kA4MMMUIQgzDzzJEkS5tUW5QMITkP/OHvzvkHSKNYxBFPnIS4DfpFUdIpKjwknSzaaRXupEOyR7/Nz53ntfQO9L6AfzWvhTfgeAXqb/Na4zZUL8PRmTIdMyf5JX2xGDwdyJNMQs0FlE9nYl2d3vSVASi5d93nJihdg/dV133bdd33PTHfwant7fmzF/vXMLYEw+ewuQXNcfnmzB/7KMvt4/+dlRXu/AMFQHfYB6nQZwAAAMBQTFRFpd7unNbu0+z1cKPg8+bo0en0t+nxtLS0kLjiAAD/sL7qarT/Vf//AKqqAH///7+/qqr/AAAAT+PnVdjk+/3+a6jac5fXkeXtpNjsaLTdldfqcufs//77jrnjjcfmWsridIzVcLviqOTv+vz8btrpjqbda8Tkf///WPP2bPT3AP//0vH3rLzojvL0mKziWrjckfP1p/b2hpzbqv//wuz0stnu7/X3g5virLzp0vb4f39/WsPe0eb15ez5yNfvsPb3+/flewAAAEB0Uk5Tptxt/h6NcgPmAbIDAwMCBAMA/v7//v7+/v7+/Qf8/f7+/v0u//3+Av/9Af/q0fv/+aj/A/+PRv/RVQL+VktyjsWhesMAAAMSSURBVHjajZUJe6IwEIaDV889EitCCFGIcih41XOt7f//VzuTAKK23f1U4kzeTL7k4UkILfQ6iSl9plQcSL5YELJtQY7Gk1iUBCnaCf4mVH14XsJAiZc3ftEYu/5coPEzbS07lDZSzRmluaJq+SHMgAKFORqLJG0vU1ZX4rXzJLEU/SFK9JUKmJexRcKulC6Yl+YHY4IgqfKEef0+u5XOpssWTkzgoRaYXTD2KYtOlgI8kHgicp3z2Ocs5tMPWBuJ6VJb7LMvpEukW/pK6CH9rmhZIxeCUJJUY792wNIDJS2L/Q/KiCDK66L6rPs96inSMahnGq3PvDKvQwgz/bDZlTwt869fWiPE6v5bBRpWiVGhKsTSZ9yq0FHNwKgeFLQ2MECNQsiG6+k0LJFwaoJwVKKNkUY5ZNcvqLUha4FZ9gF2dnTUKA9fjEKOtcqgH3JNEnwJLV3V4S+lAD0HgA66g64lJuSJNkbHCFCn6g15NQOW5biULYXXpcP5PDrWUYfzWhAiyvtvYIAMnGjugoFp0TmFYfWAD46cdzeIRpK7rnSqSg6iTmUG0AGguCwrkDKay6obySoA2w6fS84jREkgXfjobmftGFI3YagDGfHojAaGhfUUYC3growiGaHXDXA96TZdo+BSrjuPJHyjDqDvge/2XOnDs9dzrzQPIilhvIxws5SUwEg/0O0VLWWAqMulwoOo1fabPR8g37ClXPDl95quDALZUOYgohvr3tKsf8Ei6fZ8y7I2eFri8faTCqE0dclKHUklBH36XZyveGST5jVryGBDHzRQnNriLj75NnTYAI+RuC8H+Sq+E/W7YELFvW0EMKpna7JpiYera0PQN9++FJK2f6J3Vygc4e/XLM7QKC+NGgqp7Q3rq6pmHQW1s3EdHFvtem+FCvq+z+zxbDYba81gK+xs/05vbkO4PGZDfzgc2qsVkquVDf/94Uxd3YaIiqyJ0w8roYXdXlRlawYUsZolY4bsMiJuDejb8/Q4Xu12GrObu9WMbOmZrO8AJtWpQR73WZbtH8kbJB7OJP0Lexe4QcoX1z8AAAAASUVORK5CYII="><span class="badge" id="badge" data-part="badge" data-state="idle" hidden></span></div>
<div class="titles"><div class="line"><h1 class="name" id="name" data-part="name"></h1><span class="state" id="state" data-part="state" data-state="idle" hidden></span><span class="cost" id="cost" data-part="cost" hidden></span></div></div>
<button class="stop" id="stop" data-part="stop" type="button" hidden>Stop</button>
</div>
<div class="dialog" id="dialog" data-part="dialog"><button class="earlier" id="earlier" data-part="earlier" type="button" hidden></button><div class="live-status" id="livestatus" data-part="live-status" role="status" hidden></div></div>
<button class="down" id="down" data-part="down" type="button" hidden>↓ down</button>
<div class="queue" id="queue"></div>
<div class="foot"><span></span><button class="clear" id="clear" data-part="clear" type="button" title="start a new thread: nothing is deleted, the earlier one stays recallable">clear</button></div>
<div class="input"><div class="field"><textarea id="text" data-part="text" rows="1" placeholder="Message" aria-label="Message"></textarea><button class="sendnow" id="sendnow" data-part="send-now" type="button" hidden>Send now</button><button class="send" id="send" data-part="send" type="button" aria-label="Send">Send</button></div></div>
`;

// pure
var FROM = /^\[from ([^\]\s·]+)[^\]]*\]\s*/;
var SPOT = /\n?\[at (-?\d+),(-?\d+)\]$/;
var SETUP_BLOCK = /\n\[canvas setup\][\s\S]*$/;
var THINK = /<think>[\s\S]*?(?:<\/think>|$)/g;
var REPLY_HEAD = /^\[reply to \d+ · ([^\]·]+?)(?: · [^\]]*)?\]/;
var MONITOR_HEAD = /^\[monitor (\d+) · job (\d+) · from (.+?) call (\S+?)(?: · "([^"]*)")?( · job ended)?\]\s*/;
var INQ_HEAD = /^\[reply to \d+ · user inquiry[^\]]*\]\s*/;
var MALFORMED = "[malformed call — nothing ran]";

// the end of the JSON value that opens at t[j] ({ or [): the index past its close, or -1 when the text ends first
function jsonEnd(t, j) {
  var depth = 0, str = false;
  for (var i = j; i < t.length; i++) {
    var c = t[i];
    if (str) { if (c === "\\") i++; else if (c === '"') str = false; continue; }
    if (c === '"') str = true;
    else if (c === "{" || c === "[") depth++;
    else if ((c === "}" || c === "]") && --depth === 0) return i + 1;
  }
  return -1;
}
// the kernel's reading of a call (dialect/mod.rs): a TOP-LEVEL JSON object whose first key is
// "name" or "arguments", naming one of our tools or carrying arguments; one inside code
// (a fence, a backtick span) or thinking is a mention; one cut off runs to the end
var TOOLS = ["send", "done", "inquiry_answer", "keep", "line_summary", "stop"];
function isCall(o) {
  if (!o || typeof o !== "object" || Array.isArray(o)) return false;
  var k = Object.keys(o)[0];
  if (k !== "name" && k !== "arguments") return false;
  // a call carries its arguments; one of our tools without them is a call written wrong
  return "arguments" in o && (typeof o.name === "string");
}
function oursHead(j) {
  var m = /^\{\s*"name"\s*:\s*"([^"\\]*)"/.exec(j);
  return m ? TOOLS.indexOf(m[1]) >= 0 : /^\{\s*"arguments"/.test(j);
}
// t with code (fences, backtick spans) and thinking blanked, every index kept
function codeMasked(t) {
  var blank = function (s) { return s.replace(/[^\n]/g, " "); };
  var u = t.replace(THINK, function (m) { return blank(m); });
  u = u.replace(/^([ ]*)(`{3,}|~{3,})[^\n]*\n[\s\S]*?(?:^\1?\2[`~]*[ \t]*$|(?![\s\S]))/gm, function (m) { return blank(m); });
  return u.replace(/(`+)(?:(?!\n\n)[\s\S])*?\1/g, function (m) { return blank(m); });
}
function callSpans(text) {
  var spans = [], i = 0;
  for (;;) {
    var m = /[\{\[]/.exec(text.slice(i));
    if (!m) break;
    var j = i + m.index, e = jsonEnd(text, j);
    if (e < 0) {
      if (oursHead(text.slice(j))) spans.push({ start: j, end: text.length, json: text.slice(j), whole: false });
      // an unclosed value holds every later opener: nested, never a call
      break;
    }
    var v = null;
    try { v = JSON.parse(text.slice(j, e)); } catch (err) { v = undefined; }
    if (v === undefined) {
      // a broken call of ours is one span to the end of its line (what is inside it is no call)
      if (oursHead(text.slice(j))) {
        var nl = text.indexOf("\n", j), stop = nl < 0 ? text.length : nl;
        spans.push({ start: j, end: stop, json: text.slice(j, stop), whole: false, broken: true });
        i = stop;
      } else i = j + 1;
      continue;
    }
    if (isCall(v)) spans.push({ start: j, end: e, json: text.slice(j, e), whole: true });
    i = e;
  }
  // a call inside code or thinking is a mention: judged with every whole call filled in
  var fill = text;
  spans.forEach(function (sp) { if (sp.whole) fill = fill.slice(0, sp.start) + text.slice(sp.start, sp.end).replace(/[^\n]/g, "x") + fill.slice(sp.end); });
  var masked = codeMasked(fill);
  return spans.filter(function (sp) { return sp.whole ? masked[sp.start] === "x" : masked[sp.start] === "{"; });
}
function words(t) {
  var spans = callSpans(t), u = t;
  for (var i = spans.length - 1; i >= 0; i--) u = u.slice(0, spans[i].start) + u.slice(spans[i].end);
  return u.replace(THINK, "").trim();
}
// the answer a person gave to an inquiry: a JSON reply {"answer": …}, or its cut-off head; null when this is not one
function inquiryAnswer(t) {
  var m = INQ_HEAD.exec(t);
  if (!m) return null;
  var rest = t.slice(m[0].length);
  try { var o = JSON.parse(rest); return typeof o.answer === "string" ? o.answer : null; } catch (e) { /* cut off */ }
  var q = /^\{\s*"answer"\s*:\s*"((?:[^"\\]|\\.)*)/.exec(rest);
  if (!q) return null;
  try { return JSON.parse('"' + q[1] + '"'); } catch (e2) { return q[1]; }
}
// who wrote a stored row: its `attributes.source`; a row naming none is the chat's own (`own`), as
// the Rust readers take it
function writerOf(m, own) {
  var a = m && m.attributes;
  return a && typeof a.source === "string" ? a.source : own;
}
// "[from planner · msg 4] hello" -> the sender is the meta line, the rest the text. The line is
// the chat's own, read only when its sender is the row's writer: a person's typed one, naming
// another sender, is plain text (#1243); the chat's own row (`own`) carries its line as written
function parseFrom(text, writer, own) {
  var m = FROM.exec(text);
  return m && writer && (m[1] === writer || writer === own) ? { sender: m[1], text: text.slice(m[0].length) } : { sender: "", text: text };
}
// a stored person message, as shown: setup block, spot and sender header taken off
function personText(text, writer, own) {
  var spot = SPOT.exec(text);
  var t = (spot ? text.slice(0, spot.index) : text).replace(SETUP_BLOCK, "");
  var f = parseFrom(t, writer, own);
  // the person's answer to an inquiry arrives as a message: it shows as the answer itself
  var a = inquiryAnswer(f.text);
  return a !== null ? { sender: f.sender, text: a.trim() } : f;
}
// an exec job's end message ("[exec job <id> ended] {result}"): the head stays, the JSON result is pretty-printed; text that does not parse stays as it is
var EXEC_END = /^\[exec job \d+ ended\]/;
function execEndText(text) {
  var m = EXEC_END.exec(text);
  if (!m) return null;
  try {
    var v = JSON.parse(text.slice(m[0].length).trim());
    if (v !== null && typeof v === "object") return m[0] + "\n" + JSON.stringify(v, null, 2);
  } catch (e) { /* not JSON: shown as it is */ }
  return text;
}
function monitorOf(text, writer, own) {
  var f = parseFrom(text, writer, own);
  if (f.sender === "") return null;
  var m = MONITOR_HEAD.exec(f.text);
  if (!m) return null;
  return { tag: "monitor " + m[1] + " · job " + m[2] + (m[5] ? ' "' + m[5] + '"' : "") + (m[6] ? " · ended" : ""), lines: f.text.slice(m[0].length).replace(/\s+$/, "") };
}
// the calls a text makes: one entry each (a cut-off call head still counts one)
function callsOf(text) {
  var calls = [];
  callSpans(text).forEach(function (sp) {
    var target = "", verb = "", name = "";
    if (sp.whole) {
      try {
        var o = JSON.parse(sp.json), a = o.arguments || {};
        name = typeof o.name === "string" ? o.name : "";
        target = a.routing && typeof a.routing.target_id === "string" ? a.routing.target_id : "";
        verb = a.payload && typeof a.payload.type === "string" ? a.payload.type : "";
      } catch (e) { /* not JSON: counts as no call */ }
    } else {
      var n = /"name"\s*:\s*"([^"]*)"/.exec(sp.json), t = /"target_id"\s*:\s*"([^"]*)"/.exec(sp.json), v = /"type"\s*:\s*"([^"]*)"/.exec(sp.json);
      name = n ? n[1] : ""; target = t ? t[1] : ""; verb = v ? v[1] : "";
    }
    if (name) calls.push({ target: target || name, verb: verb, args: text.slice(sp.start, sp.end) });
  });
  return calls;
}
// a row that is a tool call (assistant, calls only) or its replies (the next user message the chat
// wrote: one or several `[reply to …]`; `own`: the chat wrote it, a person's typed one is plain text)
function toolOf(role, text, own) {
  if (role === "assistant" && words(text) === "") {
    var calls = callsOf(text);
    if (calls.length > 0) return { calls: calls };
  }
  if (role === "user" && own && REPLY_HEAD.test(text)) {
    var replies = [];
    text.split(/(?=\[reply to \d+ · )/).forEach(function (part) {
      var r = REPLY_HEAD.exec(part);
      if (r) replies.push({ label: r[1], text: part.replace(/\s+$/, "") });
    });
    return { replies: replies };
  }
  return null;
}
function newGroup() { return { kind: "tools", calls: [] }; }
function addTool(g, t) {
  if (t.calls) { t.calls.forEach(function (c) { g.calls.push({ id: "", target: c.target, verb: c.verb, args: c.args, reply: null }); }); return; }
  t.replies.forEach(function (rp) {
    var open = null;
    for (var i = 0; i < g.calls.length; i++) if (g.calls[i].reply === null) { open = g.calls[i]; break; }
    if (open) open.reply = rp.text;
    else g.calls.push({ id: "", target: "", verb: rp.label, args: "", reply: rp.text });
  });
}
function groupTitle(g) {
  var verbs = [];
  g.calls.forEach(function (c) { var v = c.verb || c.target; if (v && verbs.indexOf(v) < 0) verbs.push(v); });
  var n = g.calls.length;
  return { n: n + " tool call" + (n === 1 ? "" : "s"), verbs: verbs.join(", ") };
}
// the agents on show: an embed row puts a name card in its place, a later unembed takes it out
function cardRows(rows) {
  var out = {};
  rows.forEach(function (m) {
    if ((m.kind !== "embed" && m.kind !== "unembed") || typeof m.head !== "string") return;
    if (m.kind === "embed" && typeof m.id === "number") out[m.head] = m.id; else delete out[m.head];
  });
  return out;
}
// a run of consecutive reports with one head is the first with repeat: n
function collapseReports(rows) {
  var out = [];
  rows.forEach(function (m) {
    var last = out[out.length - 1];
    var rep = typeof m.head === "string" && m.head.indexOf(MALFORMED) >= 0;
    if (rep && last && typeof last.head === "string" && last.head === m.head) { last.repeat = (last.repeat || 1) + 1; return; }
    out.push(Object.assign({}, m));
  });
  return out;
}
// the phases that end a call, or come outside one (`paused`, `idle`): nothing of it runs any more
var ENDS = { done: 1, failed: 1, stalled: 1, paused: 1, idle: 1 };
function endsCall(phase) { return ENDS[phase] === 1; }
// a call that ended with one of these reasons is not a failure
var CALM = { "": 1, ok: 1 };
// the agent's state, as the header shows it: working while a call runs, asks you while an
// inquiry is open, failed when the last call ended with a failure reason, done after a good one
function stateOf(phase, reason, asks) {
  if (asks > 0) return "asks";
  if (phase === "thinking" || phase === "streaming" || phase === "tool_calling") return "working";
  if (!CALM[reason || ""]) return "failed";
  return reason === "ok" ? "done" : "idle";
}
// "send now" is offered while a reply is being generated: the phases of a running call
function sendNowShown(phase) { return phase === "thinking" || phase === "streaming" || phase === "tool_calling"; }
// the `send` call of a typed message: `force` cuts the reply in flight (#1103)
function sendArgs(typed, me, force) {
  var a = { type: "send", text: typed, client_id: me };
  if (force) a.force = true;
  return a;
}
// the word for a running call, as the tree shows it
function phaseWord(phase) {
  return phase === "thinking" ? "thinking" : phase === "streaming" ? "writing" : phase === "tool_calling" ? "using tools" : "";
}
// "asks you · 12 min": the age of the oldest open inquiry (`ts` is seconds since the epoch)
function inquiryAge(ts, nowMs) {
  if (typeof ts !== "number" || !(ts > 0)) return "";
  var min = Math.floor((nowMs / 1000 - ts) / 60);
  if (min < 1) return "just now";
  return min < 60 ? min + " min" : Math.floor(min / 60) + " h";
}
// the chat's latest line (`line_summary {text, ts}`, `ts` in seconds) while it is recent, else ""
// (the head then shows the call state, as without a line)
var RECENT_SECS = 600;
function lineShown(line, nowMs) {
  if (!line || typeof line.text !== "string" || typeof line.ts !== "number") return "";
  return nowMs / 1000 - line.ts <= RECENT_SECS ? line.text.replace(/\s+/g, " ").trim() : "";
}
// the meta line over a message from another agent
function metaOf(sender, name) { return sender && sender !== "user" ? sender + " to " + name : ""; }
// `code` spans of a text, in order: [{text, code}]
function codeSpans(text) {
  var out = [], re = /`([^`\n]+)`/g, at = 0, m;
  while ((m = re.exec(text)) !== null) {
    if (m.index > at) out.push({ text: text.slice(at, m.index), code: false });
    out.push({ text: m[1], code: true });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ text: text.slice(at), code: false });
  return out;
}
// a digest cuts a long message at 120 characters; the loaded head holds it whole
var CUT = 120;
function bodyOf(m, texts) {
  var head = typeof m.head === "string" ? m.head : "";
  var full = texts && typeof m.id === "number" ? texts.get(m.id) : undefined;
  return typeof m.bytes === "number" && m.bytes > CUT && typeof full === "string" ? full : head;
}
// history rows (+ the thoughts kept on their rows: id -> {text, cut}; + the whole texts: id -> text) -> what the transcript shows, in order
function shapeRows(rows, thoughts, texts, agent) {
  var out = [];
  var group = null;
  var shown = cardRows(rows);
  collapseReports(rows).forEach(function (m) {
    var role = String(m.role || ""), head = bodyOf(m, texts), kind = m.kind || "";
    if (kind === "embed" || kind === "unembed") {
      group = null;
      if (kind === "embed" && shown[head] === m.id) out.push({ kind: "card", agent: head });
      return;
    }
    var t = thoughts && typeof m.id === "number" ? thoughts.get(m.id) : undefined;
    var writer = writerOf(m, agent);
    var tool = kind === "notice" ? null : toolOf(role, head, writer === agent);
    if (tool) {
      if (!group) { group = newGroup(); out.push(group); }
      addTool(group, tool);
      return;
    }
    group = null;
    if (t) out.push({ kind: "think", text: t.text, cut: t.cut || 0 });
    var bad = role === "user" ? head.indexOf(MALFORMED) : -1;
    if (bad >= 0) { out.push({ kind: "report", text: head.slice(bad) + (m.repeat ? " ×" + m.repeat : "") }); return; }
    if (kind === "notice") return;
    var ex = role === "user" ? execEndText(head) : null;
    if (ex !== null) { out.push({ kind: "msg", role: "user", sender: "", muted: true, text: ex }); return; }
    var mon = role === "user" ? monitorOf(head, writer, agent) : null;
    if (mon) { out.push({ kind: "monitor", tag: mon.tag, text: mon.lines }); return; }
    if (role === "user") {
      var p = personText(head, writer, agent);
      out.push({ kind: "msg", role: "user", sender: p.sender, text: p.text });
    } else {
      var w = words(head);
      if (w !== "") out.push({ kind: "msg", role: "assistant", sender: "", text: w, cost: passCost(m) });
      // the calls written in the same message are a run of their own, after its words
      var written = w !== "" ? callsOf(head).filter(function (c) { return c.target !== "done"; }) : [];
      if (written.length > 0) { group = newGroup(); out.push(group); addTool(group, { calls: written }); }
    }
  });
  return out;
}
// the newest `keep` history rows, oldest first: the newest page, then back with `before` until `keep` are drawn
async function historyTail(call, keep) {
  keep = keep || 300;
  var win = [], bytes = 0, lastId = 0, total = 0, args = { type: "history" };
  for (var page = 0; page < 1000 && win.length < keep; page++) {
    var r = await call(args);
    if (r === null || r === undefined) break;
    var rows = Array.isArray(r.rows) ? r.rows : [];
    if (page === 0 && typeof r.total === "number") total = r.total;
    rows.forEach(function (m) {
      if (typeof m.bytes === "number") bytes += m.bytes;
      if (typeof m.id === "number") lastId = Math.max(lastId, m.id);
    });
    win = rows.concat(win);
    if (typeof r.next !== "number") break;
    args = { type: "history", before: r.next };
  }
  if (win.length > keep) win = win.slice(win.length - keep);
  return { rows: win, bytes: bytes, lastId: lastId, earlier: Math.max(0, total - win.length) };
}
// the loaded head (the `rows` verb), from the rows newer than `from` (absent: its first row), following `next`
async function readHead(call, pageSize, from) {
  var out = [], after = from;
  for (var page = 0; page < 20; page++) {
    var args = { type: "rows", limit: pageSize || 200 };
    if (after !== undefined) args.after = after;
    var r = await call(args);
    var got = r && Array.isArray(r.rows) ? r.rows : [];
    out = out.concat(got);
    if (!r || r.next === null || r.next === undefined) break;
    after = r.next;
  }
  return out;
}
// the id just before the first drawn row: where the full rows of the drawn ones start
function firstId(rows) {
  for (var i = 0; i < rows.length; i++) if (typeof rows[i].id === "number") return rows[i].id - 1;
  return undefined;
}
// the thoughts kept on rows: id -> {text, cut}
function thoughtsOf(rows) {
  var out = new Map();
  rows.forEach(function (x) {
    // an EMPTY thinking ("", #973: the pass thought, its text hidden) draws no thought box
    if (typeof x.id === "number" && typeof x.thinking === "string" && x.thinking !== "") out.set(x.id, { text: x.thinking, cut: typeof x.thinking_cut === "number" ? x.thinking_cut : 0 });
  });
  return out;
}
// the whole texts of rows: id -> text
function textsOf(rows) {
  var out = new Map();
  rows.forEach(function (x) { if (typeof x.id === "number" && typeof x.content === "string") out.set(x.id, x.content); });
  return out;
}
// the text a tool call or reply shows: its first TOOL_LINES lines and, when there are more, a button that shows the rest.
// `mk` makes an element, as `el` does (tag, class, text); the result is the nodes to put in the call's row.
var TOOL_LINES = 20;
function toolText(mk, text) {
  var lines = text.replace(/\n+$/, "").split("\n"), pre = mk("pre", "", text);
  pre.dataset.part = "tool-text";
  if (lines.length <= TOOL_LINES) return [pre];
  var head = lines.slice(0, TOOL_LINES).join("\n"), rest = lines.length - TOOL_LINES, open = false, more = mk("button", "more");
  more.type = "button"; more.dataset.part = "tool-more";
  function paint() {
    pre.textContent = open ? text : head;
    more.textContent = open ? "show less" : "show " + rest + " more line" + (rest === 1 ? "" : "s");
  }
  more.onclick = function () { open = !open; paint(); };
  paint();
  return [pre, more];
}
// end pure

export function mount(ctx) {
  var style = document.createElement("style");
  style.textContent = (typeof ctx.page.skin === "string" ? ctx.page.skin + "\n" : "") + STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = MARKUP;

  var AGENT = ctx.id;
  // the agent holding the questions asked of the person (ai-core's `web::PERSON`)
  var PERSON = "__PERSON__";
  // the page's model for this agent: it was here before this view and stays after it
  var model = ctx.page.keep(function () { return cmNew("web_" + Math.random().toString(36).slice(2, 10)); });
  var me = model.me;
  // what the last view left running is not known now: the first reads say (boot)
  cmLost(model);
  cmPhase(model, "idle");
  var $ = function (id) { return ctx.root.getElementById(id); };
  var dialog = $("dialog"), queue = $("queue"), text = $("text");
  var s = function (d, k) { return d && typeof d[k] === "string" ? d[k] : ""; };
  var o = function (d, k) { return d && d[k] !== null && typeof d[k] === "object" ? d[k] : {}; };
  // THE ONE WAY OUT: the chat's own verbs (and the questions it asked the person)
  var call = function (p) { return ctx.agent.call(p); };
  var el = function (tag, cls, txt) { var e = document.createElement(tag); if (cls) e.className = cls; if (txt !== undefined) e.textContent = txt; return e; };

  // FOLLOWING (#1242): at the last message new rows keep the view at the end; scrolled up they do
  // not, and the "down" control jumps back and follows again
  var statusEl = $("livestatus"), downBtn = $("down");
  function drawDown() { downBtn.hidden = !cmDownShown(model); }
  dialog.addEventListener("scroll", function () { cmScrolled(model, dialog.scrollTop, dialog.scrollHeight, dialog.clientHeight); drawDown(); });
  downBtn.onclick = function () { cmFollow(model); dialog.scrollTop = dialog.scrollHeight; drawDown(); };
  var follower = new MutationObserver(function () { if (model.following) dialog.scrollTop = dialog.scrollHeight; });
  follower.observe(dialog, { childList: true, subtree: true, characterData: true });

  var tail = null; // the open tool group: {g, box}
  // everything drawn in the conversation goes before the live status row, which stays the last
  function put(node) { dialog.appendChild(node); dialog.appendChild(statusEl); return node; }
  function push(node) { tail = null; put(node); return node; }
  function notice(txt, cls) { return push(el("div", "notice" + (cls ? " " + cls : ""), txt)); }
  var title = AGENT; // the agent's shown name, once reflect has answered
  // a message's words: `code` spans of an agent's text become chips; the text itself stays whole
  function fill(node, txt, role) {
    node.textContent = "";
    if (role !== "assistant") { node.textContent = txt; return; }
    codeSpans(txt).forEach(function (sp) { node.append(sp.code ? codeChip(sp.text) : document.createTextNode(sp.text)); });
  }
  function codeChip(t) { var c = el("code", "", t); c.dataset.part = "code"; return c; }
  function bubble(role, txt, sender, muted, cost) {
    var w = el("div", "who " + role + (muted ? " muted" : "")), m = el("div", "msg");
    m.dataset.part = "msg:" + role;
    if (sender) w.appendChild(el("div", "meta", sender));
    fill(m, txt, role);
    w.appendChild(m);
    if (cost) { var pc = el("div", "pass-cost", cost); pc.dataset.part = "pass-cost"; w.appendChild(pc); }
    return w;
  }

  function drawGroup(t) {
    var title = groupTitle(t.g);
    t.sum.textContent = "";
    var tn = el("span", "n", title.n), tv = el("span", "verbs", title.verbs);
    tn.dataset.part = "tools-name"; tv.dataset.part = "tools-verbs";
    t.sum.append(tn, tv);
    t.body.textContent = "";
    t.g.calls.forEach(function (c) {
      var row = el("div", "call");
      row.dataset.part = "tool-call";
      row.appendChild(el("div", "ct" + (c.reply === null ? " run" : ""), (c.target ? c.target + " " : "") + c.verb));
      if (c.args) toolText(el, c.args).forEach(function (n) { row.appendChild(n); });
      if (c.reply !== null) toolText(el, c.reply).forEach(function (n) { row.appendChild(n); });
      t.body.appendChild(row);
    });
  }
  function groupEl(g) {
    var box = el("details", "tools"), sum = el("summary"), body = el("div");
    box.dataset.part = "tools";
    box.append(sum, body);
    var t = { g: g, box: box, sum: sum, body: body };
    drawGroup(t);
    return t;
  }
  function openGroup() {
    if (tail) return tail;
    var t = groupEl(newGroup());
    put(t.box);
    live.push(t.box);
    tail = t;
    return t;
  }
  function thinkEl(txt, cut) {
    var d = el("details", "think"), tb = el("div", "body", txt);
    d.dataset.part = "think"; tb.dataset.part = "think-body";
    d.append(el("summary", "", "thought · " + txt.length + " chars" + (cut > 0 ? " (+" + cut + " cut)" : "")), tb);
    return d;
  }
  // a CARD: the embedded agent drawn by its own renderer, mounted by the page (`ctx.page.mount`)
  var mounted = new Map(); // card element -> its unmount
  function cardEl(agent) {
    var c = el("div", "card"), head = el("div", "ch"), cb = el("div", "cb");
    c.dataset.agent = agent; c.dataset.part = "card";
    head.append(el("span", "k", "embedded"), el("span", "id", agent));
    c.append(head, cb);
    try { mounted.set(c, ctx.page.mount(agent, cb)); } catch (e) { cb.append(el("div", "notice error", "✕ " + (e && e.message ? e.message : e))); }
    return c;
  }
  // the cards inside `node` (or `node` itself) leave: each one's renderer unmounts
  function release(node) {
    mounted.forEach(function (off, c) {
      if (c !== node && !node.contains(c)) return;
      mounted.delete(c);
      try { if (typeof off === "function") off(); } catch (e) {}
    });
  }
  function drawItems(items) {
    items.forEach(function (it) {
      if (it.kind === "tools") { var t = groupEl(it); tail = null; put(t.box); }
      else if (it.kind === "think") push(thinkEl(it.text, it.cut));
      else if (it.kind === "card") push(cardEl(it.agent));
      else if (it.kind === "report") notice(it.text, "report warn");
      else if (it.kind === "monitor") { var b = bubble("assistant", it.text, it.tag); push(b); }
      else push(bubble(it.role, it.text, metaOf(it.sender, title), it.muted === true, it.cost));
    });
  }

  // THE CALLS: this view's own (sent from here) and every other one of the agent (the
  // terminal, another page, another agent) — one model, many view-models
  var qel = new Map(); // a queued send of the model -> its bubble in #queue
  var drafts = {};
  // the nodes this view's running call drew live (its parts): not stored yet, so a redraw
  // keeps them after the rows it draws; they become plain nodes when the call ends
  var live = [];
  function busy() { return model.inflight !== null || model.queued.length > 0 || model.running; }
  function refresh() { if (gone) return; $("stop").hidden = !busy(); $("sendnow").hidden = !sendNowShown(model.phase); }
  function phase(p, reason) {
    cmPhase(model, p, reason);
    drawState();
    refresh();
  }
  // a queued send's bubble leaves #queue (its stored row is drawn from the history)
  function unqueued(qs) { qs.forEach(function (q) { var b = qel.get(q); qel.delete(q); if (b) b.remove(); }); }
  // THE LIVE STATUS ROW (#1250): never stored, drawn from the model, last in the conversation
  function drawLive() {
    var t = cmStatus(model);
    statusEl.textContent = t;
    statusEl.hidden = t === "";
  }
  // the chat's running cost in the head (#970); nothing while no pass was priced
  function drawCost() {
    var c = $("cost");
    if (!c) return;
    var t = runningCost(model);
    c.textContent = t;
    c.hidden = t === "";
  }
  // the header's state: the badge on the avatar and the pill by the name — the pill shows the
  // chat's latest line while it is recent, else the call state
  function drawState() {
    if (gone) return;
    drawLive();
    drawCost();
    var st = stateOf(model.phase, model.reason, model.asks);
    var badge = $("badge"), pill = $("state");
    var glyph = { asks: "?", failed: "×", done: "✓" }[st] || "";
    if (badge) {
      badge.dataset.state = st;
      badge.textContent = glyph;
      badge.hidden = st === "idle";
    }
    if (!pill) return;
    var line = lineShown(model.line, Date.now());
    var label = line !== "" ? line : st === "asks" ? "asks you" + (inquiryAge(model.askTs, Date.now()) ? " · " + inquiryAge(model.askTs, Date.now()) : "") : st === "working" ? phaseWord(model.phase) : st === "failed" ? "failed · " + model.reason : "";
    pill.dataset.state = st;
    pill.dataset.phase = model.phase;
    pill.dataset.reason = model.phase === "idle" ? model.reason : "";
    pill.textContent = label;
    pill.hidden = label === "";
  }
  // THE CLOCK: the "asks you · N min" age, and whether the line is still recent, drawn again
  // from what the view holds; it reads nothing
  var clock = setInterval(drawState, 30000);
  // this view's pass started: its messages are stored by now, and a queued send settles when its row is read, not here
  function promote(sendId) {
    model.inflight = { sendId: sendId };
    model.stale = true;
    rowsSoon();
    refresh();
  }
  // THE AGENT'S STATE, read again on its events: whether a call runs (any client's), and its
  // phase while none of this view's own runs
  function followStatus() {
    if (gone) return Promise.resolve();
    return call({ type: "status", client_id: me }).then(function (snap) {
      if (gone || !snap || typeof snap !== "object" || typeof snap.error === "string") return;
      var cur = snap.current && typeof snap.current === "object" ? snap.current : null;
      model.running = cur !== null;
      if (!model.inflight && cur && cur.is_mine === true) model.inflight = { sendId: s(cur, "send_id") };
      if (!model.inflight) {
        if (cur && s(cur, "phase")) phase(s(cur, "phase"));
        else if (!cur && model.phase !== "idle") phase("idle");
      }
      refresh();
    }, function () {});
  }
  var following = false, followAgain = false;
  function follow() {
    if (following) { followAgain = true; return; }
    following = true;
    followStatus().then(function () { following = false; if (followAgain && !gone) { followAgain = false; follow(); } });
  }
  var mine = function (p) { return (!s(p, "client_id") || s(p, "client_id") === me) && (!s(p, "source") || s(p, "source") === AGENT); };
  var toMe = function (p) { return s(p, "client_id") === me && (!s(p, "source") || s(p, "source") === AGENT); };

  function tool(t) {
    var g = openGroup();
    cmTool(model, { target: s(t, "target"), verb: s(t, "verb"), reply: "reply_preview" in t ? s(t, "reply_preview") : undefined });
    var id = s(t, "call_id");
    var c = id ? g.g.calls.find(function (x) { return x.id === id; }) : undefined;
    if (!c) {
      c = { id: id, target: s(t, "target"), verb: s(t, "verb"), args: JSON.stringify(o(t, "args"), null, 2), reply: null };
      g.g.calls.push(c);
    }
    if ("reply_preview" in t) { c.reply = s(t, "reply_preview"); if (s(t, "target") === AGENT && /^(un)?embed$/.test(s(t, "verb"))) rowsSoon(); }
    drawGroup(g);
    drawLive();
  }
  function settle(id, why) {
    var d = drafts[id];
    if (!d) return;
    delete drafts[id];
    if (d.kind === "thinking" && d.text === "") { d.el.remove(); return; }
    d.el.classList.remove("live");
    if (d.kind === "thinking") d.el.setAttribute("aria-busy", "false");
    if (d.kind === "text") { d.el.classList.add("not-sent"); d.el.title = "not sent — " + why; }
  }
  function onEvent(p) {
    // the socket hands an event to every listener it held when the event came, one that
    // went during that event included
    if (gone || !p || typeof p !== "object") return;
    if (typeof p.error === "string") { notice("✕ " + p.error, "error"); return; }
    var d;
    switch (p.type) {
      case "status": {
        var ph = s(p, "phase"), det = o(p, "detail"), sid = s(det, "send_id");
        // a COPY OF A `status` CALL (this view's own read, another view's) is no event: only
        // the agent's status event carries a phase
        if (!ph) break;
        if (endsCall(ph)) soon();
        if (!mine(p)) {
          // another client's call: Stop shows while it runs, its rows are drawn when it ends
          if (endsCall(ph)) model.stale = true;
          else { model.running = true; if (!model.inflight && ph !== "retrying") phase(ph); refresh(); follow(); }
          // its pass starts once what it reads is stored: the messages it answers are drawn now
          if (ph === "thinking") { model.stale = true; rowsSoon(); }
          break;
        }
        if (ph === "thinking" || ph === "streaming") { if (!model.inflight || model.inflight.sendId !== sid) promote(sid); phase(ph); }
        else if (ph === "tool_calling") { tool(o(det, "tool")); phase(ph); }
        else if (endsCall(ph)) {
          if (model.inflight && (!sid || model.inflight.sendId === sid)) model.inflight = null;
          live = [];
          // the text it streamed is drawn again from its stored row, once that row is read
          if (streamed) { streamed = false; settling = true; }
          refresh();
          var why = s(det, "reason");
          phase("idle", why);
        }
        break;
      }
      case "part_start": {
        if (!toMe(p)) break;
        var kind = s(p, "kind");
        if (kind === "call") break; // the tool group shows calls
        if (kind === "text") streamed = true;
        var node = kind === "thinking" ? el("details", "think live") : bubble("assistant", "");
        if (kind === "thinking") {
          var nb = el("div", "body");
          node.dataset.part = "think"; nb.dataset.part = "think-body"; node.setAttribute("aria-busy", "true");
          node.append(el("summary", "", "thinking"), nb); node.dataset.t0 = String(Date.now());
        }
        push(node);
        live.push(node);
        drafts[s(p, "stream_id")] = { el: kind === "thinking" ? node : node.querySelector(".msg"), kind: kind, text: "" };
        break;
      }
      case "part_delta":
        if (!toMe(p)) break;
        d = drafts[s(p, "stream_id")];
        if (!d) break;
        d.text += s(p, "text");
        if (d.kind === "thinking") d.el.querySelector(".body").textContent = d.text;
        else if (d.kind === "text") fill(d.el, d.text, "assistant");
        break;
      case "part_end":
        if (!toMe(p)) break;
        d = drafts[s(p, "stream_id")];
        if (!d) break;
        if (p.ok === false) { settle(s(p, "stream_id"), "malformed"); break; }
        delete drafts[s(p, "stream_id")];
        if (d.kind === "thinking") {
          if (d.text.trim() === "") d.el.remove();
          else { d.el.classList.remove("live"); d.el.setAttribute("aria-busy", "false"); d.el.querySelector("summary").textContent = "thought for " + ((Date.now() - Number(d.el.dataset.t0)) / 1000).toFixed(1) + "s"; }
        }
        break;
      case "part_abort": if (toMe(p)) settle(s(p, "stream_id"), s(p, "reason") || "aborted"); break;
      case "done": soon(); if (mine(p)) { model.inflight = null; refresh(); } else model.stale = true; break;
      // the chat's new line (#709): the head shows it while it is recent
      case "line_summary_changed":
        if (s(p, "source") === AGENT && typeof p.ts === "number") { model.line = { text: s(p, "text"), ts: p.ts }; drawState(); }
        break;
      // a question this agent asked the person opened or closed (the holder publishes it here too)
      case "inquiry_opened": case "inquiry_closed": if (s(p, "asker") === AGENT) inquiries(); break;
      case "context": {
        if (!mine(p)) break;
        var cd = o(p, "detail");
        if (s(p, "phase") === "too_small") { notice("context too small — " + s(cd, "hint"), "error"); phase("idle"); refresh(); break; }
        var folded = typeof cd.folded === "number" ? cd.folded : 0, dropped = typeof cd.dropped_messages === "number" ? cd.dropped_messages : 0, kept = typeof cd.kept_messages === "number" ? cd.kept_messages : 0;
        if (folded === 0 && dropped === 0) break;
        notice(folded > 0 ? "context folded · " + folded + " older part" + (folded === 1 ? "" : "s") + " summarized · " + kept + " kept (recall to page back)" : "context compacted · " + s(cd, "strategy") + " · " + dropped + " dropped → " + kept + " kept (recall to page back)");
        break;
      }
    }
  }

  // INQUIRIES this agent asked the person: `user` holds them
  // shown: the open cards by `re`, kept over a redraw (a redraw never takes a card away under a click);
  // answered: this session's answered cards, kept over a redraw
  var shown = {}, answered = [], heldRe = {};
  function inquiryEl(q) {
    var re = Number(q.re), kind = s(q, "kind") || "text";
    var card = el("section", "inq"), row = el("div", "row"), st = el("div", "st"), qq = el("div", "q", s(q, "text"));
    card.dataset.part = "inquiry"; qq.dataset.part = "inquiry-question"; st.dataset.part = "inquiry-status"; card.dataset.state = "open";
    card.append(el("div", "k", "Question for you"), qq, row, st);
    function lock(on) { row.querySelectorAll("button,input").forEach(function (b) { b.disabled = on; }); }
    function reply(answer, shownAs) {
      lock(true);
      // kept over a redraw from the moment it is sent: the call it wakes can redraw before the answer returns
      if (answered.indexOf(card) < 0) answered.push(card);
      heldRe[re] = true;
      // the person answers: the page's own call on the person's agent, never through the chat
      ctx.page.answer(PERSON, re, answer).then(function (r) {
        if (gone) return;
        if (r && typeof r.error === "string") { st.textContent = "✕ " + r.error; lock(false); answered.splice(answered.indexOf(card), 1); delete heldRe[re]; return; }
        card.classList.add("answered");
        card.dataset.state = "answered";
        row.textContent = "";
        st.textContent = "✓ you answered: " + shownAs;
        again();
      });
    }
    function button(label, fn, primary) { var b = el("button", primary ? "primary" : "", label); b.dataset.part = "inquiry-option"; b.type = "button"; b.onclick = fn; return b; }
    function again() { inquiries(); }
    var opts = (Array.isArray(q.options) ? q.options : []).map(function (x) {
      if (x !== null && typeof x === "object") { var v = String(x.value !== undefined ? x.value : x.label); return { value: v, label: String(x.label !== undefined ? x.label : v) }; }
      return { value: String(x), label: String(x) };
    });
    if (kind === "confirm") row.append(button("Yes", function () { reply(true, "yes"); }, true), button("No", function () { reply(false, "no"); }));
    else if (kind === "single") opts.forEach(function (x) { row.append(button(x.label, function () { reply(x.value, x.label); })); });
    else if (kind === "multi") {
      var picks = [];
      opts.forEach(function (x) { var l = el("label"), c = el("input"); c.type = "checkbox"; c.value = x.value; picks.push(c); l.append(c, " " + x.label); row.append(l); });
      row.append(button("Answer", function () { var ch = picks.filter(function (c) { return c.checked; }).map(function (c) { return c.value; }); if (ch.length) reply(ch, ch.join(", ")); }, true));
    }
    if (kind !== "confirm" && kind !== "multi") {
      var inp = el("input"); inp.type = "text"; inp.placeholder = kind === "single" ? "Or answer in your own words" : "Your answer"; inp.setAttribute("aria-label", "Your answer");
      var go = function () { var v = inp.value.trim(); if (v) reply(v, v); };
      inp.onkeydown = function (e) { if (e.key === "Enter") go(); };
      var free = el("div", "free");
      var gb = button("Answer", go); gb.dataset.part = "inquiry-answer";
      free.append(inp, gb);
      row.append(free);
    }
    return card;
  }
  async function inquiries() {
    if (gone) return;
    var r = await call({ type: "inquiries" }).catch(function () { return null; });
    if (gone) return;
    var open = r && Array.isArray(r.inquiries) ? r.inquiries : [];
    model.asks = open.length;
    model.askTs = open.reduce(function (lo, q) { return typeof q.ts === "number" && (lo === 0 || q.ts < lo) ? q.ts : lo; }, 0);
    drawState();
    var still = {};
    open.forEach(function (q) {
      var re = Number(q.re);
      if (!Number.isFinite(re)) return;
      still[re] = true;
      if (shown[re] || heldRe[re]) return;
      shown[re] = inquiryEl(q);
      push(shown[re]);
    });
    // closed elsewhere (another client answered, or it timed out): the card goes; one answered here stays
    Object.keys(shown).forEach(function (re) {
      if (still[re] || heldRe[re]) return;
      shown[re].remove();
      delete shown[re];
    });
  }

  // rows after the last seen: embed cards and the checker's reports arrive as rows, not events
  // streamed: this view's call drew text live; settling: that call ended, its answer row not read yet
  var streamed = false, settling = false;
  async function newRows() {
    if (gone) return;
    var read = function (a) { return call(Object.assign({ type: "history" }, a)).catch(function () { return null; }); };
    var rowsOf = function (h) { return h && Array.isArray(h.rows) ? h.rows : []; };
    var fresh = model.lastRow > 0 ? rowsOf(await read({ after: model.lastRow })) : [];
    if (gone) return;
    if (fresh.length === 0) fresh = rowsOf(await read({})).filter(function (m) { return typeof m.id === "number" && m.id > model.lastRow; });
    if (gone) return;

    // the rows read settle the queued sends they hold; the person's messages are drawn from the history
    var settled = cmSeen(model, fresh, rowPerson);
    if (settled.length > 0) { unqueued(settled); model.stale = true; refresh(); }
    drawLive();
    drawCost();
    fresh.forEach(function (m) {
      if (m.kind === "embed" || m.kind === "unembed") {
        var have = dialog.querySelector('.card[data-agent="' + CSS.escape(s(m, "head")) + '"]');
        if (m.kind === "unembed") { if (have) { release(have); have.remove(); } }
        else if (!have) push(cardEl(s(m, "head")));
      } else if (s(m, "head").indexOf(MALFORMED) >= 0) notice(s(m, "head").slice(s(m, "head").indexOf(MALFORMED)), "report warn");
    });
    // the answer row of a call that streamed is stored: its live text (a call form's raw text
    // among it) gives way to the row as drawn
    if (settling && fresh.some(function (m) { return m.role === "assistant"; })) { settling = false; model.stale = true; }
    // tool calls and their replies are rows, not events: a run that ended is drawn from the stored rows
    if (model.stale || fresh.some(function (m) { return m.kind !== "notice" && toolOf(String(m.role || ""), typeof m.head === "string" ? m.head : "", writerOf(m, AGENT) === AGENT) !== null; })) {
      await drawHistory(keepRows);
    }
  }
  // the person's text of a stored row (a queued send settles by it while its ack is not here yet)
  function rowPerson(m) { return m.role === "user" ? personText(s(m, "head"), writerOf(m, AGENT), AGENT).text : null; }
  var timer = null, rowTimer = null;
  function soon() { if (timer) return; timer = setTimeout(function () { timer = null; followStatus().then(function () { if (gone) return; inquiries(); newRows(); }); }, 250); }
  // THE PAGE'S RECONNECT (#1244): the socket came back or live events were dropped: whatever the
  // view held of a running call is not known, rows may be missing; it reads all of it again
  function resync() {
    if (gone) return;
    cmLost(model);
    refresh();
    followStatus().then(function () { if (gone) return; inquiries(); newRows(); });
  }
  function rowsSoon() { if (rowTimer) return; rowTimer = setTimeout(function () { rowTimer = null; newRows(); }, 60); }

  // SEND / STOP / CLEAR
  function submit(force) {
    var typed = text.value.trim();
    if (!typed) return;
    text.value = "";
    text.style.height = "";
    model.draft = "";
    cmFollow(model);
    drawDown();
    var q = cmQueue(model, typed);
    var b = bubble("user", typed, "");
    b.classList.add("queued");
    queue.appendChild(b);
    qel.set(q, b);
    refresh();
    var drop = function () { cmUnqueue(model, q); unqueued([q]); refresh(); };
    // the ack names the stored row: the send settles when that row is read (it may be read already,
    // or while this view is not mounted: the model holds the entry)
    call(sendArgs(typed, me, force === true)).then(function (r) {
      if (r && typeof r.error === "string") {
        cmUnqueue(model, q);
        if (gone) return;
        notice("✕ " + r.error + (typeof r.hint === "string" && r.hint ? " — " + r.hint : ""), "error");
        drop();
        return;
      }
      var settled = cmAcked(model, q, r ? r.re : undefined);
      if (gone) return;
      // the stored row is read now (or drawn again) whatever the agent is doing: no event may come
      if (settled) { unqueued([q]); model.stale = true; refresh(); }
      rowsSoon();
    }).catch(function (e) { cmUnqueue(model, q); if (!gone) { notice("✕ " + e.message, "error"); drop(); } });
  }
  function stop() { call({ type: "stop" }); }
  // the button sends while the composer holds text; with none it stops a running call
  $("send").onclick = function () { if (cmSendAction(text.value, model.inflight !== null) === "stop") stop(); else submit(); };
  $("sendnow").onclick = function () { submit(true); };
  $("stop").onclick = stop;
  text.addEventListener("keydown", function (e) { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); submit(); } });
  text.addEventListener("input", function () { model.draft = text.value; text.style.height = "auto"; text.style.height = Math.min(text.scrollHeight, 140) + "px"; });
  var onKey = function (e) { if (e.key === "Escape" && model.inflight) { e.preventDefault(); stop(); } };
  window.addEventListener("keydown", onKey);
  $("clear").onclick = function () {
    call({ type: "context_clear", why: "cleared from the chat" }).then(function (r) {
      if (gone) return;
      if (r && typeof r.error === "string") notice("✕ " + r.error, "error");
      else notice("— cleared: a new thread starts here (the earlier one is kept, recall pages back) —");
    });
  };

  // the transcript from the stored rows: the newest `keep`, their kept thoughts and whole texts
  var keepRows = 300;
  async function drawHistory(keep) {
    keepRows = keep;
    model.stale = false;
    var tl = await historyTail(call, keep);
    if (gone) return false;
    var long = tl.rows.some(function (m) { return typeof m.bytes === "number" && m.bytes > CUT; });
    var head = long || tl.rows.some(function (m) { return m.has_thinking === true; })
      ? await readHead(function (p) { return call(p).catch(function () { return null; }); }, 200, firstId(tl.rows)) : [];
    if (gone) return false;
    // the rows read settle the queued sends they hold (their stored rows are drawn below)
    unqueued(cmSeen(model, tl.rows, rowPerson));
    drawCost();
    // this view's running call keeps what it drew live: its rows are not stored yet
    var kept = live.filter(function (n) { return n.parentNode === dialog; });
    var keptTail = tail && kept[kept.length - 1] === tail.box ? tail : null;
    tail = null;
    var kids = Array.prototype.slice.call(dialog.children, 1);
    kids.forEach(function (k) { if (k !== statusEl && kept.indexOf(k) < 0) { release(k); k.remove(); } });
    drawItems(shapeRows(tl.rows, thoughtsOf(head), textsOf(head), AGENT));
    answered.forEach(push);
    Object.keys(shown).forEach(function (re) { if (answered.indexOf(shown[re]) < 0) push(shown[re]); });
    kept.forEach(push);
    tail = keptTail;
    cmDrawn(model, firstId(tl.rows) === undefined ? undefined : firstId(tl.rows) + 1, tl.lastId);
    drawLive();
    drawDown();
    var more = $("earlier");
    more.hidden = tl.earlier <= 0;
    more.textContent = "Earlier: " + tl.earlier + " message" + (tl.earlier === 1 ? "" : "s");
    more.disabled = false;
    return true;
  }
  $("earlier").onclick = function () {
    if (busy()) return;
    $("earlier").disabled = true;
    drawHistory(keepRows + 300).catch(function (e) { if (!gone) notice("✕ " + (e && e.message ? e.message : e), "error"); });
  };
  // BOOT: head, history, live snapshot, then the watch
  async function boot() {
    off = ctx.agent.on(onEvent);
    // the page's reconnect (#1244) and the model's own: the draft and the queued sends come back drawn
    offBack = ctx.page.onReconnect(resync);
    text.value = model.draft;
    model.queued.forEach(function (q) {
      var b = bubble("user", q.text, "");
      b.classList.add("queued");
      queue.appendChild(b);
      qel.set(q, b);
    });
    var rf = await ctx.agent.reflect();
    if (gone) return;
    title = s(rf, "display_name") || s(rf, "id") || AGENT;
    var ln = o(rf, "line_summary");
    if (typeof ln.text === "string" && typeof ln.ts === "number") { model.line = { text: ln.text, ts: ln.ts }; drawState(); }
    $("name").textContent = title;
    text.placeholder = "Message " + title;
    var prov = s(rf, "provider_id");
    if (!prov) notice("No model set", "warn");
    if (!(await drawHistory(300))) return;
    // scrolled up when the view went: the same place again
    if (!model.following) dialog.scrollTop = model.scroll;
    var snap = await call({ type: "status", client_id: me });
    if (gone) return;
    if (snap && typeof snap === "object") {
      var cur = o(snap, "current");
      model.running = Object.keys(cur).length > 0;
      if (model.running && cur.is_mine !== true && s(cur, "phase")) phase(s(cur, "phase"));
      if (cur.is_mine === true) {
        push(bubble("user", s(cur, "text"), ""));
        if (s(cur, "text_so_far")) live.push(push(bubble("assistant", s(cur, "text_so_far"), "")));
        model.inflight = { sendId: s(cur, "send_id") };
        var lt = o(cur, "last_tool");
        if (Object.keys(lt).length > 0) tool(lt);
        phase(s(cur, "phase") || "thinking");
      }
      refresh();
    }
    inquiries();
  }
  var off = null, offBack = null, gone = false;
  boot().catch(function (e) { if (!gone) notice("✕ " + (e && e.message ? e.message : e), "error"); });

  // UNMOUNT: the events, the clock, the timers, the key and the cards go with the frame
  return function () {
    gone = true;
    if (typeof off === "function") off();
    if (typeof offBack === "function") offBack();
    clearInterval(clock);
    if (timer) clearTimeout(timer);
    if (rowTimer) clearTimeout(rowTimer);
    follower.disconnect();
    window.removeEventListener("keydown", onKey);
    release(ctx.body);
  };
}
