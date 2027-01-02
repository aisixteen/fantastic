import { ViewModel, batch, computed, effect, signal, untracked } from "@fantastic/client/vm.js";
import { parseMarkdown, renderMarkdown, selectedSource, unread } from "@fantastic/markdown/markdown.js";
import { markdownCss } from "@fantastic/markdown/styles.js";
import { ringAt, ringCss } from "@fantastic/client/face.js";
import { MOODS, moodOf } from "@fantastic/robot/moods.js";
import { mountRobot } from "@fantastic/robot/robot.js";
import { stand } from "@fantastic/robot/stand.js";

// THE CHAT'S RENDERER (`ai_chat.tools`): the conversation, drawn in the chat's frame. An ES module
// the page mounts (`export function mount(ctx)`, no build): its DOM lives in the frame's shadow
// root (`ctx.root`), inside `ctx.body`. It reads the chat's plain `reflect` and reaches the chat
// otherwise only by the chat's own verbs (`ctx.agent.call`): history, rows, status, send, stop,
// context_clear, context_fold (back to a message, #1355), and the questions it asked the person (inquiries, #1260: the chat's own
// `inquiry`, held in its history). The person answers in the chat: a `send` whose `re` is the
// question's. It hears the chat's events with `ctx.agent.on`. An embedded agent's card is
// that agent's own renderer, mounted by the page (`ctx.page.mount`); the card's ✕ takes it out with the
// chat's `unembed` (#339).
//
// MVVM (#1100): `ChatVM` holds everything shown and takes every reply and event; `render` draws
// it and its handlers call the VM's commands. What outlives the view (queued sends, phase,
// cursors, following, the draft) is the page's model for this agent (`ctx.page.keep`, built and
// stepped by chat_state.js, put in front of this text by `chat_bundle.rs`): the VM steps it with
// chat_state's functions, handed in as its `state` service (`mount` hands the ones in front of
// it; a unit imports chat_state.js and hands its exports).

var STYLE = `
*{box-sizing:border-box}
:host{display:block;height:100%;container-type:inline-size}
.view{height:100%;margin:0}
.view{--m-short:160ms;--m-mid:220ms;--m-long:320ms}
.view{--pad:max(24px, calc((100% - 780px) / 2));display:flex;flex-direction:column;min-height:0;overflow:hidden;background:transparent;color:var(--fc-color-text-primary);font:14px/1.5 var(--fc-font-family-sans)}
button{font:inherit;color:inherit;cursor:pointer}
button:focus-visible,input:focus-visible,textarea:focus-visible,summary:focus-visible{outline:2px solid var(--fc-color-accent-base);outline-offset:2px}
.head{flex:none;display:flex;flex-wrap:wrap;align-items:center;gap:8px 14px;padding:14px var(--pad);border-bottom:1px solid var(--fc-color-line-button)}
.avatar{--corner:var(--fc-radius-panel);position:relative;flex:none;width:44px;height:44px;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-well);color:var(--fc-color-text-muted);display:flex;align-items:center;justify-content:center}
.badge{position:absolute;right:-5px;bottom:-5px;width:18px;height:18px;border-radius:var(--fc-radius-pill);box-shadow:0 0 0 2px var(--fc-color-surface-raised);background:var(--fc-color-text-subtle);color:var(--fc-color-accent-on);font:700 11px/18px var(--fc-font-family-sans);text-align:center}
.badge[hidden]{display:none}
.badge[data-state=asks]{background:var(--fc-color-status-warn)}
.badge[data-state=failed]{background:var(--fc-color-status-error)}
${ringCss(".badge[data-state=working]")}
.titles{flex:1 1 160px;min-width:0;display:flex;flex-direction:column;gap:3px}
.titles .line{display:flex;flex-wrap:wrap;align-items:center;gap:6px 10px}
.head .name{margin:0;font-size:18px;font-weight:600;letter-spacing:-.01em;line-height:1.3}
.state{font-size:11px;font-weight:600;line-height:18px;padding:0 8px;border-radius:var(--fc-radius-pill);color:var(--fc-color-text-muted);background:var(--fc-color-surface-well);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);transition:color var(--m-mid) var(--fc-easing-standard),background-color var(--m-mid) var(--fc-easing-standard)}
.state[hidden]{display:none}
.cost{font-size:11px;line-height:18px;color:var(--fc-color-text-subtle);font-variant-numeric:tabular-nums}
.cost[hidden]{display:none}
.on{display:contents;font-size:11px}
.on>span{font-size:11px;line-height:18px;color:var(--fc-color-text-subtle);font-variant-numeric:tabular-nums;max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
/* a host with a head of its own over the view says who the agent is and how it does there (#1366) */
:host([data-host-head]) .head{display:none}
.runs{height:18px;padding:0 8px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-well);color:var(--fc-color-text-muted);font-size:11px;font-weight:600;line-height:18px;box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.runs[hidden]{display:none}
.runs-list{flex:none;max-height:30%;overflow-y:auto;padding:6px var(--pad);border-top:1px solid var(--fc-color-line-button);font:12px/1.6 var(--fc-font-family-mono);color:var(--fc-color-text-muted)}
.runs-list[hidden]{display:none}
.runs-line{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.who .pass-cost,details.tools .pass-cost{flex:none;font-size:10px;color:var(--fc-color-text-subtle);font-variant-numeric:tabular-nums}
.state[data-state=asks]{color:var(--fc-color-status-warn);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line)}
.state[data-state=failed]{color:var(--fc-color-status-error);background:var(--fc-color-status-error-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-error-line)}
.field .stop{flex:none;display:flex;align-items:center;justify-content:center;width:36px;height:36px;padding:0;border:0;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-button);color:var(--fc-color-text-primary);font-size:0}
.field .stop::before{content:"";width:11px;height:11px;border-radius:var(--fc-radius-tag);background:currentColor}
.field .stop:hover{background:var(--fc-color-status-error-surface);color:var(--fc-color-status-error)}
.field .stop[hidden]{display:none}
.dialog{flex:1 1 0;min-height:0;overflow-y:auto;overscroll-behavior:contain;display:flex;flex-direction:column;gap:14px;padding:16px var(--pad) 18px;line-height:1.55}
.who{display:flex;flex-direction:column;gap:3px;max-width:85%;min-width:0}
.who.user{align-self:flex-end;align-items:flex-end}
.who.assistant{align-self:flex-start;align-items:flex-start}
.meta{font:600 12px/1.4 var(--fc-font-family-sans);color:var(--fc-color-text-muted)}
.meta .pic{display:inline-block;width:18px;height:18px;margin-right:6px;vertical-align:-5px}
.meta .pic>*{display:block;width:18px;height:18px;object-fit:contain}
.meta .pic:has(>.robot:not(.none))>:not(.robot),.meta .pic>.robot.none{display:none}
.earlier{align-self:center;height:28px;padding:0 12px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-subtle);font-size:12px}
.earlier[hidden]{display:none}
.earlier:disabled{opacity:.5;cursor:default}
.msg{padding:8px 12px;border-radius:var(--fc-radius-bubble);white-space:pre-wrap;overflow-wrap:anywhere;max-width:100%;min-width:0;box-sizing:border-box;box-shadow:var(--fc-shadow-bubble);background:var(--fc-color-surface-bubble)}
.msg>.md{overflow-x:auto;overflow-y:hidden}
/* an agent's own answer is the text itself; what came to it stands in a bubble, the person's in the accent */
.who.assistant:not(.muted) .msg{padding:0;border-radius:0;box-shadow:none;background:none}
.who.assistant:not(.muted){max-width:100%}
.who.user .msg{border-bottom-right-radius:var(--fc-radius-chip)}
.who.user.mine .msg{background:linear-gradient(135deg,var(--fc-color-accent-deep),var(--fc-color-accent-deep-end));color:var(--fc-color-accent-deep-on)}
.who.muted{align-self:flex-start;align-items:flex-start}
.who.muted .msg{background:var(--fc-color-surface-well);color:var(--fc-color-text-muted);box-shadow:none;font:12px/1.45 var(--fc-font-family-mono)}
.msg.not-sent{opacity:.5;text-decoration:line-through}
.who.queued{max-width:100%;opacity:.6;font-style:italic}
.who.ghost .msg{opacity:.6;box-shadow:none}
.who .msg{transition:opacity var(--m-mid) var(--fc-easing-standard)}
/* a bubble being written: a dot beside its last line, in the room every bubble leaves on its right (inside the
   bubble it would count as its width) */
.who.writes{position:relative}
.who.writes::after{content:"";position:absolute;left:100%;bottom:8px;width:6px;height:6px;margin-left:8px;border-radius:50%;background:var(--fc-color-text-subtle);opacity:0;transition:opacity var(--m-mid) var(--fc-easing-standard)}
.who.writes.live::after{opacity:1;animation:pulse var(--fc-duration-pulse) var(--fc-easing-in-out) infinite}
.waits{display:flex;align-items:center;gap:8px;font-size:12px;font-style:italic;color:var(--fc-color-text-muted)}
.waits button{height:24px;padding:0 10px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-raised);color:var(--fc-color-text-primary);font-size:12px;font-weight:600;font-style:normal}
.back{height:20px;padding:0 8px;border:0;border-radius:var(--fc-radius-pill);background:transparent;color:var(--fc-color-text-subtle);font-size:11px;opacity:0;transition:opacity var(--m-short) var(--fc-easing-standard)}
.who:hover>.back,.back:focus-visible{opacity:1}
@media (hover:none){.back{opacity:.6}}
.back-ask{display:flex;flex-wrap:wrap;align-items:center;gap:8px;max-width:100%;padding:8px 10px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-well);color:var(--fc-color-text-muted);font-size:12px;text-align:left}
.back-ask span{flex:1 1 100%}
.back-ask button,.aside-line{height:24px;padding:0 10px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-raised);color:var(--fc-color-text-primary);font-size:12px}
.aside{align-self:stretch;display:flex;flex-direction:column;align-items:center;gap:8px}
.aside-line{color:var(--fc-color-text-muted)}
.aside-rows{align-self:stretch;display:flex;flex-direction:column;gap:8px;padding:8px 0 8px 12px;border-left:2px solid var(--fc-color-line-button);opacity:.7}
.aside-rows[hidden]{display:none}
.live-status{align-self:flex-start;max-width:100%;overflow-wrap:anywhere;font-size:12px;font-style:italic;color:var(--fc-color-text-muted);animation:pulse var(--fc-duration-think) var(--fc-easing-in-out) infinite}
.live-status[hidden]{display:none}
.down{flex:none;align-self:center;height:28px;margin:4px 0;padding:0 14px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-subtle);font-size:12px}
.down[hidden]{display:none}
.queue{flex:none;display:flex;flex-direction:column;gap:6px;padding:0 var(--pad)}
.queue:empty{display:none}
.notice{align-self:center;max-width:92%;padding:3px 10px;border-radius:var(--fc-radius-pill);font-size:12px;color:var(--fc-color-text-muted);background:var(--fc-color-surface-well);text-align:center;white-space:pre-wrap;overflow-wrap:anywhere}
.notice.warn{color:var(--fc-color-status-warn);background:var(--fc-color-status-warn-surface)}
.notice.error{color:var(--fc-color-status-error-text);background:var(--fc-color-status-error-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-error-line)}
.notice.report{align-self:stretch;text-align:left;border-radius:var(--fc-radius-card);font:11.5px/1.45 var(--fc-font-family-mono)}
details.tools,details.think{align-self:flex-start;width:fit-content;max-width:100%;border-radius:var(--fc-radius-panel);background:var(--fc-color-surface-button);font-size:13px}
details.tools[open],details.think[open]{width:100%;box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
details.tools>summary,details.think>summary{display:flex;align-items:center;gap:8px;min-height:32px;padding:0 12px;border-radius:var(--fc-radius-panel);cursor:pointer;list-style:none;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}
details.tools>summary::-webkit-details-marker,details.think>summary::-webkit-details-marker{display:none}
details.tools>summary::before,details.think>summary::before{content:"";flex:none;width:6px;height:6px;margin:0 3px 0 1px;border-right:1.5px solid var(--fc-color-text-subtle);border-bottom:1.5px solid var(--fc-color-text-subtle);transform:rotate(45deg);transition:transform 120ms var(--fc-easing-in-out)}
details.tools:not([open])>summary::before,details.think:not([open])>summary::before{transform:rotate(-45deg)}
details.tools>summary:hover,details.think>summary:hover{background:var(--fc-color-surface-hover)}
details.tools .n{font-weight:600;flex:none;color:var(--fc-color-text-bright)}
details.tools .verbs{flex:1;min-width:0;color:var(--fc-color-text-muted);overflow:hidden;text-overflow:ellipsis}
details.think>summary{font-style:italic;color:var(--fc-color-text-muted)}
details.think.live>summary{animation:pulse var(--fc-duration-think) var(--fc-easing-in-out) infinite}
.think .body{padding:0 12px 10px;white-space:pre-wrap;overflow-wrap:anywhere;color:var(--fc-color-text-muted);max-height:320px;overflow:auto}
.call{padding:6px 12px;border-top:1px solid var(--fc-color-line-faint);overflow-wrap:anywhere}
.call .ct{font:12px var(--fc-font-family-mono);color:var(--fc-color-text-cool)}
.call .ct.run::after{content:" …";animation:pulse var(--fc-duration-pulse) var(--fc-easing-in-out) infinite}
.call pre{margin:6px 0 0;padding:8px 10px;border-radius:var(--fc-radius-control);background:var(--fc-color-surface-code);box-shadow:inset 0 0 0 1px var(--fc-color-line-faint);font:11.5px/1.5 var(--fc-font-family-mono);color:var(--fc-color-text-code);white-space:pre-wrap;word-break:break-all}
/* a reply that says it failed, in the colours of a failure; a correction of a broken call, in the warning's */
.call pre.bad{color:var(--fc-color-status-error-text);background:var(--fc-color-status-error-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-error-line)}
.report .call pre{color:var(--fc-color-status-warn-text);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line)}
details.report .n{color:var(--fc-color-status-warn)}
.report .call{border-top:0;padding-top:0}
.call .more,.who .more{margin:4px 0 0;height:24px;padding:0 10px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);color:var(--fc-color-text-subtle);font-size:11.5px}
.file-open{display:inline-block;margin:0 0 0 6px;padding:0 7px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-surface-button);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);color:var(--fc-color-text-muted);font:600 11px/18px var(--fc-font-family-sans);white-space:nowrap;vertical-align:baseline}
.file-open:hover,.files-file:hover{background:var(--fc-color-surface-hover)}
.file-row{display:flex;flex-wrap:wrap;gap:6px;margin-top:6px;white-space:normal}
.file-row .file-open{margin:0}
.files{display:flex;flex-wrap:wrap;align-items:center;gap:6px;max-width:100%;padding:6px 8px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);box-shadow:inset 0 0 0 1px var(--fc-color-line-faint)}
.files .k{font:600 10.5px var(--fc-font-family-mono);letter-spacing:.1em;text-transform:uppercase;color:var(--fc-color-text-subtle)}
.files-file.pic{padding:2px;line-height:0}
.files-thumb{display:block;height:56px;max-width:120px;object-fit:contain;border-radius:var(--fc-radius-chip)}
.files-file{max-width:100%;padding:1px 8px;border:0;border-radius:var(--fc-radius-control);background:var(--fc-color-surface-button);box-shadow:inset 0 0 0 1px var(--fc-color-line-button);font:12px/20px var(--fc-font-family-mono);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.card{align-self:stretch;display:flex;flex-direction:column;gap:8px;padding:8px 12px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);box-shadow:inset 0 0 0 1px var(--fc-color-line-faint)}
.card .ch{display:flex;align-items:center;gap:8px}
.card .cb{max-height:1200px;overflow:auto}
.card .k{font:600 10.5px var(--fc-font-family-mono);letter-spacing:.1em;text-transform:uppercase;color:var(--fc-color-text-subtle)}
.card .id{font:12px var(--fc-font-family-mono)}
.card .x{flex:none;margin-left:auto;width:24px;height:24px;padding:0;border:0;border-radius:var(--fc-radius-control);background:transparent;color:var(--fc-color-text-subtle);font-size:12px}
.card .x:hover,.card .x:focus-visible{background:var(--fc-color-surface-button);color:var(--fc-color-text-primary)}
.inq{align-self:stretch;display:flex;flex-direction:column;gap:12px;padding:16px;border-radius:var(--fc-radius-bubble);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line)}
/* several in a row are one block */
.inq+.inq{margin-top:-13px;border-top-left-radius:var(--fc-radius-tag);border-top-right-radius:var(--fc-radius-tag)}
.inq:has(+.inq){border-bottom-left-radius:var(--fc-radius-tag);border-bottom-right-radius:var(--fc-radius-tag)}
.inq .k{font-size:12px;font-weight:650;color:var(--fc-color-status-warn-text)}
.inq .q{font-size:15px;line-height:1.4;font-weight:600;white-space:pre-wrap;overflow-wrap:anywhere}
.inq .row{display:flex;flex-direction:column;gap:6px;align-items:stretch}
.inq button{min-height:38px;padding:6px 12px;border:0;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);font-size:14px;font-weight:500;text-align:left}
.inq button:hover{background:var(--fc-color-surface-hover)}
.inq button.primary{background:var(--fc-color-status-warn);color:var(--fc-color-status-warn-on);font-weight:600}
.inq label{display:flex;align-items:center;gap:8px;min-height:38px;padding:6px 12px;border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised)}
/* its number: the key that picks it while the question has the keyboard */
.inq [data-n]::before{content:attr(data-n);display:inline-block;min-width:18px;margin-right:8px;color:var(--fc-color-status-warn-text);font-weight:650;font-variant-numeric:tabular-nums}
.inq button.primary[data-n]::before{color:inherit}
.inq .free{display:flex;align-items:center;gap:6px;min-width:0;padding:3px 3px 3px 12px;border-radius:var(--fc-radius-card);background:var(--fc-color-status-warn-field)}
.inq .free:focus-within{box-shadow:var(--fc-shadow-focus)}
.inq .free input[type=text]{flex:1;min-width:0;height:32px;padding:0;border:0;outline:none;background:transparent;font:inherit;color:inherit}
.inq .free button{min-height:32px;padding:0 12px;border-radius:var(--fc-radius-control);font-weight:600}
.inq .st{font-size:12px;color:var(--fc-color-status-warn-muted)}
.inq{transition:opacity var(--m-mid) var(--fc-easing-standard)}
.inq .st:empty{display:none}
/* answered it is one line: what was asked, and the answer */
.inq.answered{flex-direction:row;align-items:baseline;gap:10px;margin-top:0;padding:0 2px;background:none;box-shadow:none}
.inq.answered .k,.inq.answered .row{display:none}
.inq.answered .q{flex:0 1 auto;min-width:0;font-size:13px;font-weight:400;color:var(--fc-color-text-muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.inq.answered .st{flex:1 1 0;min-width:40%;font-size:13px;font-weight:600;color:var(--fc-color-text-bright);overflow-wrap:anywhere}
/* the open questions of this chat, counted over the composer; a press goes to the next one */
.asks{flex:none;align-self:center;height:30px;margin:4px 0;padding:0 14px;border:0;border-radius:var(--fc-radius-pill);background:var(--fc-color-status-warn-surface);box-shadow:inset 0 0 0 1px var(--fc-color-status-warn-line);color:var(--fc-color-status-warn-text);font-size:13px;font-weight:600}
.asks[hidden]{display:none}
.desk{flex:none;padding:0 var(--pad) 16px}
/* the chat's robot is its picture */
.robot{display:block;width:100%;height:100%;border-radius:inherit;background:var(--fc-color-face-ink)}
.robot.none{display:none}
.foot{flex:none;display:flex;align-items:center;justify-content:space-between;gap:10px;min-height:28px;padding:2px 0;font-size:12px;color:var(--fc-color-text-muted)}
.foot .about{display:flex;flex-wrap:wrap;align-items:center;gap:0 10px;min-width:0}
.foot .clear{border:0;background:transparent;color:var(--fc-color-text-muted);padding:2px 8px;border-radius:var(--fc-radius-control)}
.foot .clear:hover{background:var(--fc-color-surface-button)}
.field{display:flex;align-items:flex-end;gap:6px;padding:5px;border-radius:var(--fc-radius-bubble);background:var(--fc-color-surface-field);box-shadow:inset 0 0 0 1px var(--fc-color-line-button)}
.field:focus-within{box-shadow:var(--fc-shadow-focus)}
.field .grow{position:relative;flex:1;min-width:0;min-height:36px;max-height:140px;overflow:hidden}
.field .grow::after{content:attr(data-text) "\\a";display:block;padding:8px 8px;visibility:hidden;white-space:pre-wrap;overflow-wrap:break-word}
.field textarea{position:absolute;inset:0;box-sizing:border-box;width:100%;height:100%;resize:none;margin:0;padding:8px 8px;border:0;outline:none;background:transparent;font:inherit;color:inherit}
.field .send{flex:none;display:flex;align-items:center;justify-content:center;width:36px;height:36px;padding:0;border:0;border-radius:var(--fc-radius-panel);background:linear-gradient(135deg,var(--fc-color-accent-deep),var(--fc-color-accent-deep-end));color:var(--fc-color-accent-deep-on);font-size:0}
/* its words stay on one line in a narrow cell */
.field textarea::placeholder,.inq input::placeholder{color:var(--fc-color-text-muted);opacity:1;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.field .send::before{content:"↑";font-size:20px;line-height:1;font-weight:600}
.field .sendnow{flex:none;height:36px;padding:0 12px;border:1px solid var(--fc-color-line-strong);border-radius:var(--fc-radius-card);background:var(--fc-color-surface-raised);font-weight:600}
.field .sendnow[hidden]{display:none}
.field .send:hover{background:var(--fc-color-accent-deep-hover)}
:host([data-host-head]) .dialog{padding-top:4px}
@keyframes pulse{0%,100%{opacity:1}50%{opacity:.45}}
/* MOTION: a class and its keyframes share a name (MOTIONS). An offset downward stays under the dialog's 18px of
   bottom padding: past it the conversation would grow for a moment */
.m-in{animation:m-in var(--m-mid) var(--fc-easing-standard)}
.m-sent{animation:m-sent 260ms var(--fc-easing-standard)}
.m-solid{animation:m-solid var(--m-mid) var(--fc-easing-standard)}
.m-place{animation:m-place var(--m-mid) var(--fc-easing-standard)}
.m-ask{animation:m-ask var(--m-long) var(--fc-easing-standard)}
.m-show{animation:m-show var(--m-short) var(--fc-easing-standard)}
.m-open{animation:m-open 180ms var(--fc-easing-standard)}
.m-pop{animation:m-pop var(--m-long) var(--fc-easing-standard)}
.live-status.m-show{animation:pulse var(--fc-duration-think) var(--fc-easing-in-out) infinite,m-show var(--m-short) var(--fc-easing-standard)}
/* a reply that landed: a light runs over its row, left to right, and goes; a failed one in its colour, and it
   flashes before it goes. It is moved by a transform alone: the browser draws it once */
.m-done,.m-fail{position:relative;overflow:hidden}
.m-done{--mark:var(--fc-color-status-ok)}
.m-fail{--mark:var(--fc-color-status-error)}
.m-done::after,.m-fail::after{content:"";position:absolute;inset:0;pointer-events:none;opacity:0;background:linear-gradient(90deg,color-mix(in srgb,var(--mark) 10%,transparent),color-mix(in srgb,var(--mark) 42%,transparent) calc(100% - 3px),var(--mark) calc(100% - 3px))}
.m-done::after{animation:m-done 1100ms var(--fc-easing-in-out)}
.m-fail::after{animation:m-fail 1400ms var(--fc-easing-in-out)}
@keyframes m-in{from{opacity:0;transform:translateY(10px)}}
@keyframes m-sent{from{opacity:0;transform:translateY(36px)}}
@keyframes m-solid{from{opacity:.6;transform:translateY(14px)}}
@keyframes m-place{from{transform:translateY(14px)}}
@keyframes m-ask{from{opacity:0;transform:translateY(14px) scale(.97)}}
@keyframes m-show{from{opacity:0}}
@keyframes m-open{from{opacity:0;transform:translateY(-6px)}}
@keyframes m-pop{from{opacity:0;transform:scale(.4)}60%{opacity:1;transform:scale(1.2)}}
@keyframes m-done{from{opacity:1;transform:translateX(-100%)}65%{opacity:1;transform:none}}
@keyframes m-fail{from{opacity:1;transform:translateX(-100%)}50%,75%{opacity:1;transform:none}62%{opacity:.3;transform:none}}
@container (max-width:520px){
.view{--pad:14px}
.head{flex-wrap:nowrap;gap:12px;padding:10px 12px 10px 16px}
.avatar{width:38px;height:38px}
.badge:not([data-state=working]){width:16px;height:16px;line-height:16px;right:-4px;bottom:-4px}
.titles{flex:1 1 0;gap:0}
.titles .line{flex-direction:column;align-items:flex-start;gap:0}
.head .name{font-size:16px;line-height:1.3;max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.state{padding:0;font-size:13px;font-weight:400;line-height:1.3;background:none;box-shadow:none!important}
.state[data-state=asks]{background:none}
.state[data-state=failed]{background:none}
}
/* a small screen (a cell of a wide one is narrow too, and is read as the rest of the page): room for a finger */
@media (max-width:767px){
/* its end reached, the page under it goes on */
.dialog{overscroll-behavior:auto}
.field .send,.field .stop{width:44px;height:44px}
.field .grow{min-height:44px;font-size:16px}
.field .grow::after,.field textarea{padding-block:10px}
details.tools>summary,details.think>summary{min-height:40px}
.inq .q{font-size:16px}
.inq button,.inq label{min-height:44px}
.waits button{height:36px;padding:0 14px}
.asks{height:38px}
.inq .free input[type=text]{height:44px;font-size:16px}
.inq .free button{min-height:44px}
}
@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
`;

// THE PARTS this renderer draws (`data-part`, #921): what the e2e driver addresses. A bubble is
// `msg:user` or `msg:assistant`; a run of tool calls is `tools` (its title `tools-name`, its verbs
// `tools-verbs`, each call `tool-call`, each text it shows `tool-text`, the button for its lines past the first 20 `tool-more`); a correction
// of a broken call is `report`, closed as a run is under its line `report-line` (#1452); a thinking box is `think`
// (`aria-busy` while open) with `think-body`; an inquiry card is `inquiry` (`data-state` open or
// answered) with `inquiry-question`, `inquiry-option` and `inquiry-status`, the line that counts the open ones over the
// composer `inquiry-count`. The foot's count of the
// jobs and monitors the chat's own calls run is `jobs`, the list it opens `jobs-list`, one `jobs-line` each (#1290).
// Under a message no call has read yet stand `waiting`, the word, and `waiting-send`, its "Send now" (#1354).
// A path in an agent's finished answer that the page's file list names has `file-open`, its Open button (`data-path`: the
// project path); an answer that names two files or more has `files-card` under it, each file a `files-file`, a picture
// file its small picture `files-thumb` while the card is in view (#1374).
// A message's sender line is `sender`; it holds `sender-face`, that agent's picture as the page's short agents list
// draws it (#1312), a placeholder for a sender that list has no row for.
// A stored message carries `rewind`, its "back to here" (#1355); pressed, `rewind-ask` asks with `rewind-yes` and
// `rewind-no`. The rows a rewind set aside are one `aside`: its line `aside-line`, the rows it shows `aside-rows`.
// The chat's picture is its robot, `robot` (`data-mood`: how the chat does, `data-skin`: its skin, #1481).
// An embedded agent's card is `card` (`data-agent`); `card-remove` is its ✕, which takes the card out (#339).
var PARTS = ["card", "card-remove", "dialog", "msg:", "sender", "sender-face", "tools", "tools-name", "tools-verbs", "report", "report-line", "tool-call", "tool-text", "tool-more", "think", "think-body", "inquiry", "inquiry-question", "inquiry-option", "inquiry-text", "inquiry-answer", "inquiry-status", "inquiry-count", "code", "state", "backend", "model", "context", "tokens", "cache", "cost", "pass-cost", "badge", "name", "stop", "earlier", "text", "send", "send-now", "setup", "clear", "live-status", "robot", "down", "waiting", "waiting-send", "jobs", "jobs-list", "jobs-line", "file-open", "files-card", "files-file", "files-thumb", "rewind", "rewind-ask", "rewind-yes", "rewind-no", "aside", "aside-line", "aside-rows"];
// a sender the page's agents list has no row for (#1312): a plain head and shoulders, in the line's own colour
var NOBODY = '<svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="5.6" r="2.7"/><path d="M2.9 13.6a5.1 5.1 0 0 1 10.2 0"/></svg>';
// What the ✕ of an embedded agent's card says it does (#339).
var CARD_REMOVE = "take this card out of the chat";
// The pictures one card of files shows small at most; the files past them show their names (#1374).
var CARD_PICTURES = 8;
var MARKUP = `
<div class="head">
<div class="avatar"><canvas class="robot" id="robot" data-part="robot" role="img" width="1" height="1"></canvas><span class="badge" id="badge" data-part="badge" data-state="idle" hidden></span></div>
<div class="titles"><div class="line"><h1 class="name" id="name" data-part="name"></h1><span class="state" id="state" data-part="state" data-state="idle" hidden></span></div></div>
</div>
<div class="dialog" id="dialog" data-part="dialog"><button class="earlier" id="earlier" data-part="earlier" type="button" hidden></button><div class="live-status" id="livestatus" data-part="live-status" role="status" hidden></div></div>
<button class="down" id="down" data-part="down" type="button" hidden>↓ down</button>
<div class="queue" id="queue"></div>
<button class="asks" id="asks" data-part="inquiry-count" type="button" title="go to the next open question (Alt+N)" hidden></button>
<div class="runs-list" id="runslist" data-part="jobs-list" hidden></div>
<div class="desk">
<div class="foot"><span class="about"><button class="runs" id="runs" data-part="jobs" type="button" aria-expanded="false" title="the jobs and monitors this chat's own calls run" hidden></button><span class="on" id="on"></span><span class="cost" id="cost" data-part="cost" hidden></span></span><button class="clear" id="setup" data-part="setup" type="button" title="this chat's AI backend, key, model and settings" hidden>setup</button><button class="clear" id="clear" data-part="clear" type="button" title="start a new thread: nothing is deleted, the earlier one stays recallable">clear</button></div>
<div class="input"><div class="field"><div class="grow" id="grow"><textarea id="text" data-part="text" rows="1" placeholder="Message" aria-label="Message"></textarea></div><button class="sendnow" id="sendnow" data-part="send-now" type="button" hidden>Send now</button><button class="stop" id="stop" data-part="stop" type="button" title="stop" hidden>Stop</button><button class="send" id="send" data-part="send" type="button" aria-label="Send">Send</button></div></div>
</div>
`;

// WHAT IS SHOWN: the rows and events shaped for the view (no DOM, no calls but the ones handed in)
var FROM = /^\[from ([^\]\s·]+)[^\]]*\]\s*/;
var SPOT = /\n?\[at (-?\d+),(-?\d+)\]$/;
var SETUP_BLOCK = /\n\[canvas setup\][\s\S]*$/;
var THINK = /<think>[\s\S]*?(?:<\/think>|$)/g;
var REPLY_HEAD = /^\[reply to (?:\d+|-) · ([^\]·]+?)(?: · [^\]]*)?\]/;
// the answer whose call a reply's header names (its row id), the reply's place among its replies,
// and how many calls of the answer still run
var REPLY_AT = / · ↑(\d+)(?: · (\d+) of (\d+) in batch [^\]·]*)?(?: · (\d+) still running)?\]$/;
var MONITOR_HEAD = /^\[monitor (\d+) · job (\d+) · from (.+?) call (\S+?)(?: · "([^"]*)")?( · job ended)?\]\s*/;
// the harness's report of a call written wrong: nothing of its answer ran, or the other calls did
var MALFORMED = /\[malformed call — (?:nothing|the other calls) ran\]/;

// the end of the JSON value that opens at t[j] ({ or [): the index past its close, or -1 when the text ends first
export function jsonEnd(t, j) {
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
export function isCall(o) {
  if (!o || typeof o !== "object" || Array.isArray(o)) return false;
  var k = Object.keys(o)[0];
  if (k !== "name" && k !== "arguments") return false;
  // a call carries its arguments; one of our tools without them is a call written wrong
  return "arguments" in o && (typeof o.name === "string");
}
export function oursHead(j) {
  var m = /^\{\s*"name"\s*:\s*"([^"\\]*)"/.exec(j);
  return m ? TOOLS.indexOf(m[1]) >= 0 : /^\{\s*"arguments"/.test(j);
}
// t with code (fences, backtick spans) and thinking blanked, every index kept
export function codeMasked(t) {
  var blank = function (s) { return s.replace(/[^\n]/g, " "); };
  var u = t.replace(THINK, function (m) { return blank(m); });
  u = u.replace(/^([ ]*)(`{3,}|~{3,})[^\n]*\n[\s\S]*?(?:^\1?\2[`~]*[ \t]*$|(?![\s\S]))/gm, function (m) { return blank(m); });
  return u.replace(/(`+)(?:(?!\n\n)[\s\S])*?\1/g, function (m) { return blank(m); });
}
export function callSpans(text) {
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
export function words(t, spans) {
  var u = t;
  spans = spans || callSpans(t);
  for (var i = spans.length - 1; i >= 0; i--) u = u.slice(0, spans[i].start) + u.slice(spans[i].end);
  return u.replace(THINK, "").trim();
}
// who wrote a stored row: its `attributes.source`; a row naming none is the chat's own (`own`), as
// the Rust readers take it
export function writerOf(m, own) {
  var a = m && m.attributes;
  return a && typeof a.source === "string" ? a.source : own;
}
// "[from planner · msg 4] hello" -> the sender is the meta line, the rest the text. The line is
// the chat's own, read only when its sender is the row's writer: a person's typed one, naming
// another sender, is plain text (#1243); the chat's own row (`own`) carries its line as written
export function parseFrom(text, writer, own) {
  var m = FROM.exec(text);
  return m && writer && (m[1] === writer || writer === own) ? { sender: m[1], text: text.slice(m[0].length) } : { sender: "", text: text };
}
// a stored person message, as shown: setup block, spot and sender header taken off
export function personText(text, writer, own) {
  var spot = SPOT.exec(text);
  var t = (spot ? text.slice(0, spot.index) : text).replace(SETUP_BLOCK, "");
  return parseFrom(t, writer, own);
}
// the questions `rows` answer (#1260): the `re` of the kernel's line over a message another sender wrote
var ANSWER_RE = /^\[from ([^\]\s·]+)[^\]]* · re (\d+)/;
export function answersIn(rows, own) {
  var out = [];
  rows.forEach(function (r) {
    var by = writerOf(r, own), m = r.role === "user" && by !== own ? ANSWER_RE.exec(str(r, "head")) : null;
    if (m && m[1] === by) out.push(Number(m[2]));
  });
  return out;
}
// an exec job's end message ("[exec job <id> ended] {result}"): the head stays, the JSON result is pretty-printed; text that does not parse stays as it is
var EXEC_END = /^\[exec job \d+ ended\]/;
export function execEndText(text) {
  return EXEC_END.test(text) ? laidOut(text) : null;
}
// a text that is one JSON value, or one under a `[…]` head: the value pretty-printed; any other stays as it is
function laidOut(text) {
  var m = /^\[[^\]]*\]/.exec(text), heads = m ? ["", m[0]] : [""];
  for (var i = 0; i < heads.length; i++) {
    try {
      var v = JSON.parse(text.slice(heads[i].length));
      if (v !== null && typeof v === "object") return (heads[i] ? heads[i] + "\n" : "") + JSON.stringify(v, null, 2);
    } catch (e) { /* not JSON: shown as it is */ }
  }
  return text;
}
// a `late` row: the kernel's own line, then the job's end message or the reply it keeps, laid out
function lateText(text) {
  var m = /^\[[^\]]*\]\s*/.exec(text);
  return m ? m[0].trim() + "\n" + laidOut(text.slice(m[0].length)) : text;
}
// WHAT THE CHAT'S OWN CALLS RUN (#1290), as its rows say it, in order (chat_state's `cmRan` takes
// them): each reply to a call of its own, in a row it wrote (`[reply to N · <target> <verb>]` over
// the reply), is {reply: {target, verb, text}}; its exec job's end message (`[exec job N ended]`,
// sent as its own call) is {ended: N}, on any line of a row that is no reply (a `late` row holds it
// under its own first line: the job's chain had ended). A row's whole text where `texts` holds it
// (`textsOf`), else its head.
var EXEC_ENDED = /^\[exec job (\d+) ended\]/m;
var TARGET_VERB = /^(\S+) (\S+)$/;
// `said`: what the rows' texts were read as before (`readRow`).
export function runsOf(rows, texts, own, said) {
  var out = [];
  rows.forEach(function (r) {
    if (!runsIn(r, own)) return;
    var text = bodyOf(r, texts), t = readRow(r, text, own, said);
    if (t.replies) {
      t.replies.forEach(function (rp) {
        var tv = TARGET_VERB.exec(rp.label);
        if (tv) out.push({ reply: { target: tv[1], verb: tv[2], text: rp.text.replace(REPLY_HEAD, "").trim() } });
      });
      return;
    }
    var end = EXEC_ENDED.exec(text);
    if (end) out.push({ ended: Number(end[1]) });
  });
  return out;
}
// a row that may say what the chat's own calls run: one it wrote, and no notice
export function runsIn(r, own) { return r.role === "user" && r.kind !== "notice" && writerOf(r, own) === own; }
// a row the chat wrote whose head is cut short: what it runs may be past the head (`runsOf`)
export function ownCut(r, own) {
  return runsIn(r, own) && typeof r.bytes === "number" && r.bytes > CUT;
}
export function monitorOf(text, writer, own) {
  var f = parseFrom(text, writer, own);
  if (f.sender === "") return null;
  var m = MONITOR_HEAD.exec(f.text);
  if (!m) return null;
  return { tag: "monitor " + m[1] + " · job " + m[2] + (m[5] ? ' "' + m[5] + '"' : "") + (m[6] ? " · ended" : ""), lines: f.text.slice(m[0].length).replace(/\s+$/, "") };
}
// the agents a `send`'s `to` names (one, or a list): the kernel sends each its own call, and
// `target_id` is not read then
function recipients(to) {
  return (Array.isArray(to) ? to : typeof to === "string" ? [to] : [])
    .map(function (t) { return String(t).trim(); })
    .filter(function (t) { return t !== ""; });
}
// an object, or the object its JSON text holds: a model may write `arguments` or `routing` as a text
function objectOf(v) {
  if (typeof v === "string") { try { v = JSON.parse(v); } catch (e) { v = null; } }
  return v !== null && typeof v === "object" ? v : {};
}
// the calls a text makes: one entry each (a cut-off call head still counts one); `waits`: its reply
// comes to the chat (`own`), so a `send` that hands it to nobody else, never `done`, `keep` and the like
export function callsOf(text, own, spans) {
  var calls = [];
  (spans || callSpans(text)).forEach(function (sp) {
    var targets = [""], verb = "", name = "", waits = false;
    if (sp.whole) {
      try {
        var o = JSON.parse(sp.json), a = objectOf(o.arguments), g = objectOf(a.routing);
        name = typeof o.name === "string" ? o.name : "";
        targets = recipients(g.to);
        if (targets.length === 0) targets = [typeof g.target_id === "string" ? g.target_id : ""];
        verb = typeof a.type === "string" ? a.type : "";
        waits = name === "send" && (g.reply_to === undefined || g.reply_to === "self" || g.reply_to === own);
      } catch (e) { /* not JSON: counts as no call */ }
    } else {
      var n = /"name"\s*:\s*"([^"]*)"/.exec(sp.json), t = /"target_id"\s*:\s*"([^"]*)"/.exec(sp.json), v = /"type"\s*:\s*"([^"]*)"/.exec(sp.json);
      name = n ? n[1] : ""; targets = [t ? t[1] : ""]; verb = v ? v[1] : "";
    }
    if (name) targets.forEach(function (target) {
      calls.push({ target: target || name, verb: verb, args: text.slice(sp.start, sp.end), waits: waits });
    });
  });
  return calls;
}
// a row that is a tool call (assistant, calls only) or its replies (the next user message the chat
// wrote: one or several `[reply to …]`; `own`: the chat wrote it, a person's typed one is plain text;
// `me`: the chat's id)
export function toolOf(role, text, own, me) {
  if (role === "assistant") {
    var spans = callSpans(text), calls = words(text, spans) === "" ? callsOf(text, me, spans) : [];
    if (calls.length > 0) return { calls: calls };
  }
  if (role === "user" && own && REPLY_HEAD.test(text)) return { replies: repliesIn(text) };
  return null;
}
// the replies a text holds, each from its header on
function repliesIn(text) {
  var replies = [];
  text.split(/(?=\[reply to (?:\d+|-) · )/).forEach(function (part) {
    var r = REPLY_HEAD.exec(part);
    if (!r) return;
    var at = REPLY_AT.exec(r[0]) || [];
    replies.push({ label: r[1], text: part.replace(/\s+$/, ""), up: Number(at[1] || 0), k: Number(at[2] || 0), m: Number(at[3] || 0), runs: Number(at[4] || 0) });
  });
  return replies;
}
// the chat's own row over a kernel start: what it had in flight is over, told in it or not
var RESTART = "[restart]";
// the call among `calls` (those a reply comes to, in order) that reply `rp` answers, by its header:
// a call of the answer it names, with its target and verb, at its place in the batch (counted from
// the last: the kernel's own texts come before the calls' replies); null: none waits for it
function askedOf(calls, rp) {
  var of = calls.filter(function (c) { return !rp.up || c.row === rp.up; });
  var same = of.filter(function (c) {
    // "-": refused before it ran, with no verb read, or no target
    var target = rp.label.replace(/ \S+$/, ""), verb = rp.label.slice(target.length + 1);
    return c.reply === null && (target === "-" ? c.target === "send" : c.target === target && (verb === "-" || verb === (c.verb || "?")));
  });
  var at = of[of.length - 1 - (rp.m - rp.k)];
  return same.indexOf(at) >= 0 ? at : same[0] || null;
}
export function groupTitle(g) {
  var verbs = [];
  g.calls.forEach(function (c) { var v = c.verb || c.target; if (v && verbs.indexOf(v) < 0) verbs.push(v); });
  var n = g.calls.length;
  return { n: n + " tool call" + (n === 1 ? "" : "s"), verbs: verbs.join(", ") };
}
// the line a correction folds to (#1452), in the words of a group of calls: how many broken calls it tells of (one a
// head, those it only counts, all of it as often as it came) and whether the others of the answer ran
export function reportTitle(text) {
  var times = / ×(\d+)$/.exec(text), more = /\((\d+) more malformed calls? not shown\.\)/.exec(text);
  var n = (text.match(/^\[malformed call — /gm) || [0]).length + (more ? Number(more[1]) : 0);
  n *= times ? Number(times[1]) : 1;
  return { n: n + " broken call" + (n === 1 ? "" : "s"), verbs: text.indexOf("— the other calls ran]") >= 0 ? "the other calls ran" : "nothing ran" };
}
// the agents on show: an embed row puts a name card in its place, a later unembed takes it out
export function cardRows(rows) {
  var out = {};
  rows.forEach(function (m) {
    if ((m.kind !== "embed" && m.kind !== "unembed") || typeof m.head !== "string") return;
    if (m.kind === "embed" && typeof m.id === "number") out[m.head] = m.id; else delete out[m.head];
  });
  return out;
}
// a run of consecutive reports with one head is the first with repeat: n
export function collapseReports(rows) {
  var out = [];
  rows.forEach(function (m) {
    var last = out[out.length - 1];
    var rep = typeof m.head === "string" && MALFORMED.test(m.head);
    if (rep && last && typeof last.head === "string" && last.head === m.head) { last.repeat = (last.repeat || 1) + 1; return; }
    out.push(Object.assign({}, m));
  });
  return out;
}
// the phases that end a call, or come outside one (`paused`, `idle`): nothing of it runs any more
var ENDS = { done: 1, failed: 1, paused: 1, idle: 1 };
export function endsCall(phase) { return ENDS[phase] === 1; }
// a call that ended with one of these reasons is not a failure
var CALM = { "": 1, ok: 1 };
// the agent's state, as the header shows it: working while a call runs, asks you while an
// inquiry is open, failed when the last call ended with a failure reason, done after a good one
// (`calling`: replies to its calls are out, so it is not done)
export function stateOf(phase, reason, asks, calling) {
  if (asks > 0) return "asks";
  if (phase === "thinking" || phase === "streaming" || phase === "retrying" || calling) return "working";
  if (!CALM[reason || ""]) return "failed";
  return reason === "ok" ? "done" : "idle";
}
// "send now" is offered while a reply is being generated: the phases of a running call
export function sendNowShown(phase) { return phase === "thinking" || phase === "streaming" || phase === "retrying"; }
// the `send` call of a typed message: `force` cuts the reply in flight (#1103)
export function sendArgs(typed, me, force) {
  var a = { type: "send", text: typed, client_id: me };
  if (force) a.force = true;
  return a;
}
// the word for a working agent: its running pass's phase, as the tree shows it, else a reply to a call of it is out
export function phaseWord(phase) {
  return phase === "thinking" ? "thinking" : phase === "streaming" ? "writing" : phase === "retrying" ? "retrying" : "waiting";
}
// "asks you · 12 min": the age of the oldest open inquiry (`ts` is seconds since the epoch)
export function inquiryAge(ts, nowMs) {
  if (typeof ts !== "number" || !(ts > 0)) return "";
  var min = Math.floor((nowMs / 1000 - ts) / 60);
  if (min < 1) return "just now";
  return min < 60 ? min + " min" : Math.floor(min / 60) + " h";
}
// the chat's latest line (`line_summary {text, ts}`, `ts` in seconds) while it is recent, else ""
// (the head then shows the call state, as without a line)
var RECENT_SECS = 600;
export function lineShown(line, nowMs) {
  if (!line || typeof line.text !== "string" || typeof line.ts !== "number") return "";
  return nowMs / 1000 - line.ts <= RECENT_SECS ? line.text.replace(/\s+/g, " ").trim() : "";
}
// the meta line over a message from another agent
export function metaOf(sender, name) { return sender && sender !== "user" ? sender + " to " + name : ""; }
// a digest cuts a long message at 120 characters; the loaded head holds it whole
var CUT = 120;
// the rows a chat shows first when it opens; the rest of them are drawn right after
var OPEN_ROWS = 60;
export function bodyOf(m, texts) {
  var head = typeof m.head === "string" ? m.head : "";
  var full = texts && typeof m.id === "number" ? texts.get(m.id) : undefined;
  return typeof m.bytes === "number" && m.bytes > CUT && typeof full === "string" ? full : head;
}
// WHAT A STORED ROW SAYS (#1520), read from its text `text` (`bodyOf`), for the chat `own`: `calls` or `replies`, of a row
// that is only that; `told`, the replies told in another row of the chat's own; `shows`, what is drawn for it, and
// `written`, the calls that stand after its words. A row never changes: `said` (by row id) holds what was read from
// each, and it is read again only when more of its text is there
function readRow(m, text, own, said) {
  var had = said && typeof m.id === "number" ? said.get(m.id) : undefined;
  if (had !== undefined && had.text === text) return had;
  var r = rowRead(String(m.role || ""), m.kind || "", text, writerOf(m, own), own);
  r.text = text;
  if (said && typeof m.id === "number") said.set(m.id, r);
  return r;
}
function rowRead(role, kind, text, writer, own) {
  var r = { calls: null, replies: null, told: [], shows: null, written: [] };
  if (role !== "user") {
    // (any other role is drawn as the agent's words)
    var spans = callSpans(text), w = words(text, spans), calls = kind === "notice" ? [] : callsOf(text, own, spans);
    if (role === "assistant" && w === "" && calls.length > 0) r.calls = calls;
    else if (w !== "") {
      r.shows = { kind: "msg", role: "assistant", sender: "", text: w };
      r.written = calls.filter(function (c) { return c.target !== "done"; });
    }
    if (kind === "notice") r.shows = null;
    return r;
  }
  var tool = kind === "notice" ? null : toolOf(role, text, writer === own, own);
  if (tool) {
    r.replies = tool.replies;
    return r;
  }
  if (writer === own) r.told = repliesIn(text);
  var bad = text.search(MALFORMED);
  if (bad >= 0) { r.shows = { kind: "report", text: text.slice(bad) }; return r; }
  // the harness's own re-ask of an answer with no call (`attempt`): for the model, not the person (#1307)
  if (kind === "notice" || kind === "attempt") return r;
  var ex = kind === "late" ? lateText(text) : execEndText(text);
  if (ex !== null) { r.shows = { kind: "msg", role: "user", sender: "", muted: true, text: ex }; return r; }
  var mon = monitorOf(text, writer, own);
  if (mon) { r.shows = { kind: "monitor", tag: mon.tag, text: mon.lines }; return r; }
  var p = personText(text, writer, own);
  r.shows = { kind: "msg", role: "user", sender: p.sender, text: p.text };
  return r;
}
// history rows (+ the thoughts kept on their rows: id -> {text, cut}; + the whole texts: id -> text) -> what the transcript shows, in order,
// each with the `id` of the row it is drawn from;
// `costOf(...rows)`: the small cost those assistant rows show (chat_state.js `passCost`); `said`: what the rows' texts
// were read as before (`readRow`)
export function shapeRows(rows, thoughts, texts, agent, costOf, said) {
  var out = [];
  // the open run of calls, and the answers in it that were only calls: their cost is on its line
  var group = null, only = [], asked = [];
  var shown = cardRows(rows);
  function inGroup(c) {
    if (!group) { group = { id: c.row, kind: "tools", calls: [], cost: "" }; only = []; out.push(group); }
    group.calls.push(c);
  }
  // the calls of row `id`, waiting for their replies (an answer asked again sent none of its own)
  function called(calls, id, sent) {
    calls.forEach(function (c) {
      var x = { target: c.target, verb: c.verb, args: c.args, reply: null, waits: c.waits && sent, row: id };
      inGroup(x);
      if (x.waits) asked.push(x);
    });
  }
  // a reply or a report by which no call of its answer runs any more: a call of it with no reply
  // was refused with the answer, and none comes to it (#1358)
  function settled(rp) {
    if (rp.up && !rp.runs) asked.forEach(function (c) { if (c.row === rp.up && c.reply === null) c.waits = false; });
  }
  collapseReports(rows).forEach(function (m) {
    var role = String(m.role || ""), head = bodyOf(m, texts), kind = m.kind || "";
    // the rows a rewind set aside (chat_state.js `rewound`): one line in their place
    if (kind === "aside") { group = null; out.push({ id: m.id, kind: "aside", n: m.n }); return; }
    if (kind === "embed" || kind === "unembed") {
      group = null;
      if (kind === "embed" && shown[head] === m.id) out.push({ id: m.id, kind: "card", agent: head });
      return;
    }
    var t = thoughts && typeof m.id === "number" ? thoughts.get(m.id) : undefined;
    var writer = writerOf(m, agent), row = readRow(m, head, agent, said);
    if (row.calls) {
      called(row.calls, m.id, kind !== "attempt");
      only.push(m);
      group.cost = costOf(...only);
      return;
    }
    if (row.replies) {
      row.replies.forEach(function (rp) {
        // the report beside calls that ran comes as a reply to no call
        var body = rp.label === "- -" ? rp.text.replace(REPLY_HEAD, "").trim() : "";
        if (body.search(MALFORMED) === 0) { group = null; out.push({ id: m.id, kind: "report", text: body }); settled(rp); return; }
        var c = askedOf(asked, rp);
        if (c) c.reply = rp.text;
        else inGroup({ target: "", verb: rp.label, args: "", reply: rp.text, waits: false, row: m.id });
        settled(rp);
      });
      return;
    }
    // a reply told in another row of its own (a refusal before the call ran, a late reply, a restart's)
    if (role === "user" && writer === agent) {
      row.told.forEach(function (rp) {
        var c = askedOf(asked, rp);
        if (c) c.reply = rp.text;
        settled(rp);
      });
      if (head.indexOf(RESTART) === 0) asked.forEach(function (c) { c.waits = false; });
    }
    group = null;
    if (t) out.push({ id: m.id, kind: "think", text: t.text, cut: t.cut || 0 });
    if (row.shows === null) return;
    var it = Object.assign({ id: m.id }, row.shows);
    if (it.kind === "report" && m.repeat) it.text += " ×" + m.repeat;
    if (it.role === "assistant") it.cost = costOf(m);
    out.push(it);
    // the calls written in the same message are a run of their own, after its words
    called(row.written, m.id, kind !== "attempt");
  });
  return out;
}
// the calls of the shaped rows whose reply is still out, in order
export function callsOut(items) {
  var out = [];
  items.forEach(function (e) {
    if (e.kind === "tools") e.calls.forEach(function (c) { if (c.waits && c.reply === null) out.push({ target: c.target, verb: c.verb }); });
  });
  return out;
}
// the newest `keep` history rows, oldest first: the newest page, then back with `before` until `keep` are drawn
export async function historyTail(call, keep) {
  keep = keep || 300;
  var win = [], bytes = 0, lastId = 0, total = 0, failed = false, args = { type: "history", limit: keep };
  for (var page = 0; page < 1000 && win.length < keep; page++) {
    var r = await call(args);
    // no rows in the answer: a read that failed (the socket closed under it), never an empty history
    if (!r || !Array.isArray(r.rows)) { failed = true; break; }
    var rows = r.rows;
    if (page === 0 && typeof r.total === "number") total = r.total;
    rows.forEach(function (m) {
      if (typeof m.bytes === "number") bytes += m.bytes;
      if (typeof m.id === "number") lastId = Math.max(lastId, m.id);
    });
    win = rows.concat(win);
    if (typeof r.next !== "number") break;
    args = { type: "history", before: r.next, limit: keep - win.length };
  }
  if (win.length > keep) win = win.slice(win.length - keep);
  return { rows: win, bytes: bytes, lastId: lastId, earlier: Math.max(0, total - win.length), failed: failed };
}
// the loaded head (the `rows` verb), from the rows newer than `from` (absent: its first row) up to row `to`
// (absent: its last), following `next`
export async function readHead(call, pageSize, from, to) {
  var out = [], after = from;
  for (var page = 0; page < 20; page++) {
    var size = pageSize || 200, args = { type: "rows", limit: to === undefined ? size : Math.min(size, to - after) };
    if (after !== undefined) args.after = after;
    var r = await call(args);
    var got = r && Array.isArray(r.rows) ? r.rows : [];
    out = out.concat(to === undefined ? got : got.filter(function (x) { return x.id <= to; }));
    if (!r || r.next === null || r.next === undefined || (to !== undefined && r.next >= to)) break;
    after = r.next;
  }
  return out;
}
// the members of fold `fold` (`history {fold}`), oldest first, every page of them; null: a read failed
export async function foldRows(call, fold) {
  var out = [], args = { type: "history", fold: fold };
  for (var page = 0; page < 1000; page++) {
    var r = await call(args);
    if (!r || !Array.isArray(r.rows)) return null;
    out = r.rows.concat(out);
    if (typeof r.next !== "number") break;
    args = { type: "history", fold: fold, before: r.next };
  }
  return out;
}
// the id just before the smallest one drawn (a message that came during a reply is drawn behind it): where the full rows of the drawn ones start
export function firstId(rows) {
  var ids = rows.map(function (r) { return r.id; }).filter(function (id) { return typeof id === "number"; });
  return ids.length ? Math.min.apply(null, ids) - 1 : undefined;
}
// the whole rows `whole` are of the store the history `rows` came from: each row in both was stored at one time and
// begins the same, and the newest of them has one length. A store never changes a row, so what was read of it stands
export function sameStore(whole, rows) {
  var by = new Map(whole.map(function (x) { return [x.id, x]; })), known = false;
  for (var i = rows.length - 1; i >= 0; i--) {
    var r = rows[i], w = by.get(r.id);
    if (w === undefined || typeof w.content !== "string" || typeof r.bytes !== "number") continue;
    var at = obj(r, "attributes").ts, was = obj(w, "attributes").ts;
    if (at !== undefined && was !== undefined && at !== was) return false;
    // (a head is counted in code points, each one or two places long)
    if (Array.from(w.content.slice(0, 2 * CUT)).slice(0, CUT).join("").replace(/\n/g, " ") !== str(r, "head")) return false;
    if (!known && Array.from(w.content).length !== r.bytes) return false;
    known = true;
  }
  return known;
}
// what `rows` say only as whole rows (a long text, a thought, what a fold holds) is not all among the whole rows
// read so far (`whole`: {from, last, rows}, null: none)
export function lacksWhole(rows, whole) {
  return rows.some(function (r) {
    return ((typeof r.bytes === "number" && r.bytes > CUT) || r.has_thinking === true || r.kind === "fold") && (whole === null || r.id <= whole.from || r.id > whole.last);
  });
}
// two values of plain data that say the same
function alike(a, b) {
  if (a === b) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  var k = Object.keys(a);
  return k.length === Object.keys(b).length && k.every(function (x) { return alike(a[x], b[x]); });
}
// the thoughts kept on rows: id -> {text, cut}
export function thoughtsOf(rows) {
  var out = new Map();
  rows.forEach(function (x) {
    // an EMPTY thinking ("", #973: the pass thought, its text hidden) draws no thought box
    if (typeof x.id === "number" && typeof x.thinking === "string" && x.thinking !== "") out.set(x.id, { text: x.thinking, cut: typeof x.thinking_cut === "number" ? x.thinking_cut : 0 });
  });
  return out;
}
// the whole texts of rows: id -> text
export function textsOf(rows) {
  var out = new Map();
  rows.forEach(function (x) { if (typeof x.id === "number" && typeof x.content === "string") out.set(x.id, x.content); });
  return out;
}
// the text a tool call or reply shows: its first TOOL_LINES lines and, when there are more, a button that shows the rest;
// a line longer than LINE_CHARS, about a row of the box, counts as the rows it wraps to.
// `mk` makes an element, as `el` does (tag, class, text); the result is the nodes to put in the call's row.
var TOOL_LINES = 20, LINE_CHARS = 90;
export function toolText(mk, text) {
  var pre = mk("pre", "", "");
  pre.dataset.part = "tool-text";
  return [pre].concat(folded(mk, pre, laidOut(text)));
}
// `text` in node `pre`, cut as above; the button, when there is one
function folded(mk, pre, text) {
  var rows = 0, at = 0, cut = -1;
  text.replace(/\n+$/, "").split("\n").forEach(function (line) {
    var n = Math.max(1, Math.ceil(line.length / LINE_CHARS));
    if (cut < 0 && rows + n > TOOL_LINES) cut = at + (TOOL_LINES - rows) * LINE_CHARS;
    rows += n;
    at += line.length + 1;
  });
  pre.textContent = text;
  if (cut < 0) return [];
  var head = text.slice(0, cut).replace(/\n$/, ""), rest = rows - TOOL_LINES, open = false, more = mk("button", "more");
  more.type = "button"; more.dataset.part = "tool-more";
  function paint() {
    pre.textContent = open ? text : head;
    more.textContent = open ? "show less" : "show " + rest + " more line" + (rest === 1 ? "" : "s");
  }
  more.onclick = function () { open = !open; paint(); };
  paint();
  return [more];
}

// a string field of `d`, or ""; an object field of `d`, or {}
function str(d, k) { return d && typeof d[k] === "string" ? d[k] : ""; }
function obj(d, k) { return d && d[k] !== null && typeof d[k] === "object" ? d[k] : {}; }

// an open inquiry as its card shows it: {re, kind, text, options: [{value, label}]}
export function inquiryShape(q) {
  var opts = (Array.isArray(q.options) ? q.options : []).map(function (x) {
    if (x !== null && typeof x === "object") { var v = String(x.value !== undefined ? x.value : x.label); return { value: v, label: String(x.label !== undefined ? x.label : v) }; }
    return { value: String(x), label: String(x) };
  });
  return { re: Number(q.re), kind: str(q, "kind") || "text", text: str(q, "text"), options: opts, ts: typeof q.ts === "number" ? q.ts : 0 };
}

// THE HEAD, from the model (`m`), the time (`nowMs`) and chat_state's steps (`st`): the badge on the
// avatar and the pill by the name (the chat's latest line while it is recent, else the call state),
// the running cost, Stop, Send now, the live status row and the down control
export function headOf(m, nowMs, st) {
  var state = stateOf(m.phase, m.reason, m.asks, st.cmCalling(m) || m.told);
  var line = lineShown(m.line, nowMs), age = inquiryAge(m.askTs, nowMs);
  var label = line !== "" ? line : state === "asks" ? "asks you" + (age ? " · " + age : "") : state === "working" ? phaseWord(m.phase) : state === "failed" ? "failed · " + m.reason : "";
  return {
    state: state,
    glyph: { asks: "?", failed: "×" }[state] || "",
    label: label,
    phase: m.phase,
    reason: m.phase === "idle" ? m.reason : "",
    about: st.aboutParts(m), setup: m.about.setup,
    cost: st.runningCost(m),
    status: st.cmStatus(m),
    stop: m.inflight !== null || m.queued.length > 0 || m.running,
    sendNow: sendNowShown(m.phase),
    down: st.cmDownShown(m),
  };
}

// THE TRANSCRIPT is a list of entries, in order (the view draws one node per entry):
//   {kind: "msg", role, text, meta, muted, cost}     a bubble (`live`: text, busy and notSent are signals; a
//                                                    person's: `waits`, a signal, while no call has read it, #1354)
//   {kind: "think", text, cut}                       a kept thought (`live`: text, busy, summary signals)
//   {kind: "tools", calls, cost, rev}                a run of tool calls (`rev` moves when one changes)
//   {kind: "card", agent}                            an embedded agent, drawn by its own renderer
//   {kind: "notice", text, cls}                      a notice
//   {kind: "report", text}                           a correction of a broken call
//   {kind: "inquiry", q, state, status}              a question for the person (state: open, sending, answered)
//
//   inputs     the kept model (chat_state.js), stepped by the commands and by the replies and events
//              they take; `rev` moves on each step. now (the clock), name, entries, earlier, scrollTo
//   outputs    head (`headOf`), draft, queue, placeholder; what its own calls run (#1290): its count
//              (`runsCount`) and the list it opens (`runs`)
//   commands   typed, press, submit, stop, sendWaiting, escape, clear, more, scrolled, down, answer, answerTyped,
//              answerPicked, mountCard, toggleRuns, statPaths, openPath, picture; heard (an event), resync (the page's reconnect)
//   services   agent (ctx.agent: call, reflect, on), id, page (keep, mount, onReconnect; jobs and
//              monitors: an agent's rows of the jobs and monitors the chat's calls run there; stat, open and
//              picture: whether a path an answer names is in the page's file list, its opening, and a
//              picture file's bytes for its card, #1374),
//              state (chat_state's steps), clock (now, setTimeout, setInterval and their clears)
export class ChatVM extends ViewModel {
  rev = signal(0);
  now = signal(0);
  name = signal("");
  entries = signal([]);
  earlier = signal({ n: 0, disabled: false });
  scrollTo = signal(null);
  // the list of the jobs and monitors the chat's own calls run (#1290): opened by a press; its lines
  // from the rows last read where they run, their run times by the clock
  runsOpen = signal(false);
  runs = computed(() => {
    this.rev.value;
    const now = this.now.value, rows = this.#runRows.value;
    const open = this.runsOpen.value && this.st.runsText(this.model) !== "";
    return { open: open, lines: open ? this.st.runsLines(this.model, rows.jobs, rows.monitors, now / 1000) : [] };
  });
  runsCount = computed(() => {
    this.rev.value;
    return this.st.runsText(this.model);
  });
  head = computed(() => {
    this.rev.value;
    return headOf(this.model, this.now.value, this.st);
  });
  // THE OPEN QUESTIONS (#1260), the longest waiting first
  asks = computed(() =>
    this.entries.value.filter((e) => e.kind === "inquiry" && e.state.value !== "answered").sort((a, b) => a.q.ts - b.q.ts || a.q.re - b.q.re),
  );
  draft = computed(() => {
    this.rev.value;
    return this.model.draft;
  });
  // how the chat does, for its robot (#1481): from what this model holds and nothing else
  mood = computed(() => {
    // read for its changes: a part that begins is drawn
    this.entries.value;
    const h = this.head.value, m = this.model, now = this.#live[this.#live.length - 1];
    const part = now === undefined ? "" : now.kind === "think" && now.busy.value ? "thinking" : "text";
    return moodOf({ state: h.state, phase: h.phase, calls: this.st.cmCalling(m) ? m.calls : [], jobs: Object.keys(m.jobs).length, part, queued: m.queued.length, draft: m.draft });
  });
  // which skin its robot has (`@fantastic/robot/skins.js`), as the chat's record says (`ui.robot`)
  skin = computed(() => {
    this.rev.value;
    return this.model.about.robot || "generic";
  });
  queue = computed(() => {
    this.rev.value;
    return this.#landing.concat(this.model.queued);
  });
  placeholder = computed(() => (this.name.value ? "Message " + this.name.value : "Message"));

  // the running call's send id, as its events or a status read named it
  #pass = "";
  // the entries the running call drew live (its parts): not stored yet, so a redraw keeps
  // them after the rows it draws; they become plain entries when the call ends
  #live = [];
  // the entries drawn from the stored rows, by what each is drawn from: {entry, says} (the shaped row and its meta line; a card: its agent)
  #stored = new Map();
  // the parts streaming now: stream id -> {entry, kind, text}
  #drafts = {};
  // the open inquiry cards by `re`, kept over a redraw (a redraw never takes a card away under a click);
  // this session's answered cards, kept over a redraw; the ones answered here
  #shown = {};
  #answered = [];
  // the last call heard to end, by its send id: a status read may say it still runs (the read was
  // answered before the end, or the chat still stores its last rows); quiet: no other call was heard since
  #ended = "";
  #quiet = false;
  // the status reads in the order they were asked, and the newest one answered: answers may come out of order
  #reads = 0;
  #read = 0;
  #heldRe = {};
  // the view's own errors and warnings, in no stored row: a redraw keeps them until the person sends again
  #told = [];
  // streamed: the running call drew text live; settling: that call ended, its answer row not read yet
  #streamed = false;
  #settling = false;
  // an answer's row was read while an answer still streamed: it may be that one's own, drawn live too
  #early = false;
  // the drawings from the stored rows, in the order they began, and the newest one drawn
  #drawings = 0;
  #drawn = 0;
  // the newest stored rows as last read: {rows, total} (chat_state.js `cmJoined`); null: not known, the next look reads them all
  #held = null;
  // the reading and drawing of stored rows that runs (null: none), and the look for new rows that waits for its end
  #last = null;
  #waits = null;
  #following = false;
  // the question gone to last (`nextAsk`), by its `re`
  #gone = null;
  #followAgain = false;
  #timer = null;
  #rowTimer = null;
  #keepRows = 300;
  // the rows last read of the chat's jobs and monitors (#1290), by id; the newest read
  #runRows = signal({ jobs: {}, monitors: {} });
  #runsSeq = 0;
  // what is read now (the boot, a reconnect): its rows are drawn without motion; the newest read counts
  #hush = null;
  // the stored rows were drawn once; they are being drawn for the first time now
  #drew = false;
  #first = false;
  // the queued sends whose rows were read and are not drawn yet: they stay in the queue until they are
  #landing = [];
  // for the view's motion: the entries that draw a row again that was drawn before, and this page's queued
  // sends that the drawing being made holds as rows
  redrawn = new WeakSet();
  sent = [];
  // what the chat's whole rows said when the transcript was last drawn: the folds, the thoughts, the whole texts
  #whole = { folds: new Map(), thoughts: new Map(), texts: new Map() };

  constructor({ agent, id, page, state, clock }) {
    super();
    this.agent = agent;
    this.id = id;
    this.page = page;
    this.st = state;
    this.clock = clock;
    // the page's model for this agent: it was here before this view and stays after it
    this.model = page.keep(() => state.cmNew("web_" + Math.random().toString(36).slice(2, 10)));
    this.me = this.model.me;
    // what the last view left running is not known now: the first reads say (boot)
    state.cmLost(this.model);
    state.cmPhase(this.model, "idle");
    this.now.value = clock.now();
    // THE CLOCK: the "asks you · N min" age, and whether the line is still recent, drawn again; it reads nothing
    const tick = clock.setInterval(() => {
      this.now.value = clock.now();
    }, 30000);
    this.own(() => clock.clearInterval(tick));
    this.own(() => {
      if (this.#timer) clock.clearTimeout(this.#timer);
      if (this.#rowTimer) clock.clearTimeout(this.#rowTimer);
    });
    this.#stillWhile(
      this.#boot().catch((e) => {
        if (!this.disposed) this.#notice("✕ " + (e && e.message ? e.message : e), "error");
      }),
    );
  }

  /** True while what is drawn was there before this view or came while it was away: nothing moves. */
  get still() {
    return this.#hush !== null || this.#first;
  }
  // the view is still until `p` ends, or a later read's
  #stillWhile(p) {
    const my = (this.#hush = {}), end = () => {
      if (this.#hush === my) this.#hush = null;
    };
    p.then(end, end);
  }

  /** The person's name shown on messages from other agents: the reflect's, else the id. */
  get title() {
    return this.name.peek() || this.id;
  }

  /** True while the view follows new rows (at the last message). */
  following() {
    return this.model.following;
  }

  // THE ONE WAY OUT: the chat's own verbs
  #call(p) {
    return this.agent.call(p);
  }

  // the model was stepped: what is shown follows
  #bump() {
    batch(() => {
      this.now.value = this.clock.now();
      this.rev.value++;
    });
  }

  #phase(p, reason) {
    this.st.cmPhase(this.model, p, reason);
    this.#bump();
  }

  // ENTRIES: everything drawn goes in order (the view keeps the live status row last)
  #push(e) {
    const list = this.entries.peek().filter((x) => x !== e);
    list.push(e);
    this.entries.value = this.#waitingLast(list);
    return e;
  }
  // `list` with the messages the running call has not read (#1354) marked, and last: below the answer
  // still being written, in the order they were sent
  #waitingLast(list) {
    const waits = [];
    const rest = list.filter((e) => {
      if (e.waits === undefined) return true;
      e.waits.value = this.st.cmWaits(this.model, e.ts);
      if (e.waits.peek()) waits.push(e);
      return !e.waits.peek();
    });
    return rest.concat(waits);
  }
  // the call the model knows of began at `at` (none: no call runs): the messages it has not read are drawn waiting
  #runs(at) {
    if (this.model.since === (typeof at === "number" ? at : 0)) return;
    this.st.cmRuns(this.model, at);
    batch(() => {
      const list = this.entries.peek(), next = this.#waitingLast(list);
      if (next.some((e, i) => e !== list[i])) this.entries.value = next;
    });
  }
  #remove(e) {
    const list = this.entries.peek();
    if (list.includes(e)) this.entries.value = list.filter((x) => x !== e);
  }
  #notice(text, cls) {
    const e = this.#push({ kind: "notice", text: text, cls: cls || "" });
    if (cls === "error" || cls === "warn") this.#told.push(e);
    return e;
  }

  // the shaped rows as entries, the ones drawn already kept (#1327): the view keeps a node per
  // entry, so what the person opened, selected or typed in it stays; `stamps`: when each row was
  // stored, by its id
  #entriesOf(items, stamps) {
    const before = this.#stored;
    this.#stored = new Map();
    return items.map((it) => {
      const key = it.kind === "card" ? "card " + it.agent : it.kind + " " + it.id;
      const says = it.kind === "card" ? it.agent : [it, metaOf(it.sender, this.title)], had = before.get(key), as = had !== undefined && alike(had.says, says);
      const e = as ? had.entry : this.#entryOf(it), at = had !== undefined && it.kind === "tools" ? had.entry : e;
      if (had !== undefined && at !== had.entry) this.redrawn.add(e);
      if (it.kind === "tools") {
        if (had === undefined) e.rev = signal(0);
        else if (!as) {
          at.calls = e.calls;
          at.cost = e.cost;
          at.rev.value++;
        }
      }
      if (it.kind === "msg" && it.role === "user" && it.muted !== true && at.waits === undefined) {
        at.waits = signal(false);
        at.ts = stamps.get(it.id);
      }
      // a stored message offers the way back to it (#1355)
      if (it.kind === "msg" && at.row !== undefined && at.asking === undefined) at.asking = signal(false);
      if (it.kind === "aside" && at.open === undefined) this.#asideNew(at);
      if (it.id !== undefined) this.#stored.set(key, { entry: at, says: says });
      return at;
    });
  }
  // a shaped row as its entry; a message from another agent carries its meta line
  #entryOf(it) {
    if (it.kind === "tools") return { kind: "tools", calls: it.calls, cost: it.cost };
    if (it.kind === "think") return { kind: "think", text: it.text, cut: it.cut };
    if (it.kind === "card") return { kind: "card", agent: it.agent };
    if (it.kind === "report") return { kind: "report", text: it.text };
    if (it.kind === "aside") return { kind: "aside", fold: it.id, n: it.n };
    if (it.kind === "monitor") return { kind: "msg", role: "assistant", text: it.text, meta: it.tag, muted: false, cost: "" };
    return { kind: "msg", role: it.role, text: it.text, meta: metaOf(it.sender, this.title), sender: it.sender, muted: it.muted === true, cost: it.cost || "", row: it.id };
  }
  // the line of a rewind's rows: closed, its rows not read yet
  #asideNew(e) {
    e.open = signal(false);
    e.inner = signal(null);
  }

  // this view's pass started: its messages are stored by now, and a queued send settles when its row is read, not here
  #promote(sendId) {
    this.model.inflight = { sendId: sendId };
    this.model.stale = true;
    this.#rowsSoon();
    this.#bump();
  }

  // THE AGENT'S STATE, read again on its events: whether a call runs (any client's), and its
  // phase while none of this view's own runs. Resolves to the running call's send id ("": none
  // runs), undefined when the read said nothing
  #followStatus() {
    if (this.disposed) return Promise.resolve();
    const my = ++this.#reads;
    return this.#call({ type: "status", client_id: this.me }).then(
      (snap) => {
        if (this.disposed || !snap || typeof snap !== "object" || typeof snap.error === "string") return;
        // a read asked later is answered: this one says what was before it
        if (my < this.#read) return;
        this.#read = my;
        const m = this.model;
        let cur = snap.current && typeof snap.current === "object" ? snap.current : null;
        // that call's end was told: it runs no more, whatever this answer says. Another one heard
        // since asked for a read of its own
        if (cur && this.#ended !== "" && str(cur, "send_id") === this.#ended) {
          if (!this.#quiet) return;
          cur = null;
        }
        m.running = cur !== null;
        this.#runs(cur ? cur.started_at : 0);
        if (!m.inflight && cur && cur.is_mine === true) m.inflight = { sendId: str(cur, "send_id") };
        if (!m.inflight) {
          if (cur && str(cur, "phase")) this.#phase(str(cur, "phase"));
          else if (!cur && m.phase !== "idle") this.#phase("idle");
        }
        this.#bump();
        return str(cur, "send_id");
      },
      () => {},
    );
  }
  #follow() {
    if (this.#following) {
      this.#followAgain = true;
      return;
    }
    this.#following = true;
    this.#followStatus().then(() => {
      this.#following = false;
      if (this.#followAgain && !this.disposed) {
        this.#followAgain = false;
        this.#follow();
      }
    });
  }
  #mine(p) {
    return (!str(p, "client_id") || str(p, "client_id") === this.me) && (!str(p, "source") || str(p, "source") === this.id);
  }
  // an event of this chat's pass, whoever woke it: every view of the chat draws its parts (#1327)
  #here(p) {
    return !str(p, "source") || str(p, "source") === this.id;
  }
  // the pass ended: what it drew live are plain entries now, and its text is drawn again from its
  // stored row, once that row is read; true when it streamed text and its rows are still to come (a
  // cancelled pass stored its rows before its end is told)
  #over(why) {
    const text = this.#streamed && why !== "cancelled";
    this.#written();
    this.#live = [];
    this.#streamed = false;
    if (text) this.#settling = true;
    if (this.#early) this.model.stale = true;
    this.#early = false;
    return text;
  }

  // no part is being written any more: a pass can end with no end told of its part (a restart)
  #written() {
    Object.keys(this.#drafts).forEach((id) => {
      this.#drafts[id].entry.busy.value = false;
    });
  }

  // a part that streamed ends without being kept: an empty thought goes, a text is marked not sent
  #settle(id, why) {
    const d = this.#drafts[id];
    if (!d) return;
    delete this.#drafts[id];
    if (d.kind === "thinking" && d.text === "") {
      this.#remove(d.entry);
      return;
    }
    d.entry.busy.value = false;
    if (d.kind === "text") d.entry.notSent.value = why;
  }

  /** An event of the chat. The socket hands an event to every listener it held when the event
   *  came, one that went during that event included: a gone view takes none. */
  heard(p) {
    if (this.disposed || !p || typeof p !== "object") return;
    if (typeof p.error === "string") {
      this.#notice("✕ " + p.error, "error");
      return;
    }
    const m = this.model;
    let d;
    switch (p.type) {
      case "status": {
        const ph = str(p, "phase"), det = obj(p, "detail"), sid = str(det, "send_id");
        // a COPY OF A `status` CALL (this view's own read, another view's) is no event: only
        // the agent's status event carries a phase
        if (!ph) break;
        if (!endsCall(ph) || str(det, "reason") !== "error") this.st.cmTold(m, det);
        if (endsCall(ph)) this.#soon();
        else if (ph !== "retrying") this.#pass = sid;
        else this.st.cmRetry(m, det);
        // another agent's reply refused while a pass runs (`error`) ends no pass
        if (endsCall(ph) && sid && str(det, "reason") !== "error") {
          this.#ended = sid;
          this.#quiet = true;
        } else if (!endsCall(ph)) this.#quiet = false;
        if (!endsCall(ph)) this.#runs(det.started_at);
        else if (str(det, "reason") !== "error") this.#runs(0);
        if (!this.#mine(p)) {
          // another client's call: Stop shows while it runs, its rows are drawn when it ends
          if (endsCall(ph)) {
            const why = str(det, "reason");
            // this page's own pass still runs: another agent's reply was refused, no pass ended
            if (why === "error" && sid && m.inflight && m.inflight.sendId === sid) break;
            if (!this.#over(why)) m.stale = true;
            // how it ended is the chat's state, whoever woke it (#1327); `paused` and `idle` end no
            // pass, nor does an `error` of no pass: another agent's reply that did not reach the chat
            if (why && (sid || why !== "error")) this.#phase(m.phase, why);
          } else {
            m.running = true;
            if (!m.inflight) this.#phase(ph);
            this.#bump();
            this.#follow();
          }
          // its pass starts once what it reads is stored: the messages it answers are drawn now
          if (ph === "thinking") {
            m.stale = true;
            this.#rowsSoon();
          }
          break;
        }
        if (ph === "thinking" || ph === "streaming") {
          if (!m.inflight || m.inflight.sendId !== sid) this.#promote(sid);
          this.#phase(ph);
        } else if (ph === "retrying") this.#phase(ph);
        else if (endsCall(ph)) {
          if (m.inflight && (!sid || m.inflight.sendId === sid)) m.inflight = null;
          const why = str(det, "reason");
          this.#over(why);
          if (why === "cancelled") m.stale = true;
          this.#phase("idle", why);
        }
        break;
      }
      case "part_start": {
        if (!this.#here(p)) break;
        const kind = str(p, "kind");
        if (kind === "text") this.#streamed = true;
        const e =
          kind === "thinking"
            ? { kind: "think", live: true, text: signal(""), busy: signal(true), summary: signal("thinking"), t0: this.clock.now() }
            : { kind: "msg", role: "assistant", meta: "", live: true, text: signal(""), busy: signal(true), notSent: signal("") };
        this.#live.push(e);
        this.#push(e);
        this.#drafts[str(p, "stream_id")] = { entry: e, kind: kind, text: "" };
        break;
      }
      case "part_delta":
        if (!this.#here(p)) break;
        d = this.#drafts[str(p, "stream_id")];
        if (!d) break;
        d.text += str(p, "text");
        if (d.kind === "thinking" || d.kind === "text") d.entry.text.value = d.text;
        break;
      case "part_end":
        if (!this.#here(p)) break;
        d = this.#drafts[str(p, "stream_id")];
        if (!d) break;
        if (p.ok === false) {
          this.#settle(str(p, "stream_id"), "malformed");
          break;
        }
        delete this.#drafts[str(p, "stream_id")];
        if (d.kind === "thinking") {
          if (d.text.trim() === "") this.#remove(d.entry);
          else
            batch(() => {
              d.entry.busy.value = false;
              d.entry.summary.value = "thought for " + ((this.clock.now() - d.entry.t0) / 1000).toFixed(1) + "s";
            });
        } else d.entry.busy.value = false;
        break;
      case "part_abort":
        if (this.#here(p)) this.#settle(str(p, "stream_id"), str(p, "reason") || "aborted");
        break;
      // a copy of a message's call: its row is stored now, whatever runs (#1327)
      case "send":
      case "inquiry":
        m.stale = true;
        this.#rowsSoon();
        break;
      case "done":
        this.#soon();
        if (this.#mine(p)) {
          m.inflight = null;
          this.#bump();
        } else if (!this.#settling) m.stale = true;
        break;
      // the chat's new line (#709): the head shows it while it is recent
      case "line_summary_changed":
        if (str(p, "source") === this.id && typeof p.ts === "number") {
          m.line = { text: str(p, "text"), ts: p.ts };
          this.#bump();
        }
        break;
      // a question this agent asked the person opened or closed (its own event)
      case "inquiry_opened":
      case "inquiry_closed":
        if (str(p, "asker") === this.id) this.#inquiries();
        break;
      case "context": {
        if (!this.#mine(p)) break;
        const cd = obj(p, "detail");
        if (str(p, "phase") === "too_small") {
          this.#notice("context too small — " + str(cd, "hint"), "error");
          this.#phase("idle");
          break;
        }
        const folded = typeof cd.folded === "number" ? cd.folded : 0,
          dropped = typeof cd.dropped_messages === "number" ? cd.dropped_messages : 0,
          kept = typeof cd.kept_messages === "number" ? cd.kept_messages : 0;
        if (folded === 0 && dropped === 0) break;
        this.#notice(
          folded > 0
            ? "context folded · " + folded + " older part" + (folded === 1 ? "" : "s") + " summarized · " + kept + " kept (recall to page back)"
            : "context compacted · " + str(cd, "strategy") + " · " + dropped + " dropped → " + kept + " kept (recall to page back)",
        );
        break;
      }
    }
  }

  // INQUIRIES this agent asked the person: its own, read from its history
  async #inquiries() {
    if (this.disposed) return;
    const r = await this.#call({ type: "inquiries" }).catch(() => null);
    if (this.disposed) return;
    const m = this.model;
    const open = r && Array.isArray(r.inquiries) ? r.inquiries : [];
    m.asks = open.length;
    m.askTs = open.reduce((lo, q) => (typeof q.ts === "number" && (lo === 0 || q.ts < lo) ? q.ts : lo), 0);
    this.#bump();
    const still = {};
    open.forEach((q) => {
      const re = Number(q.re);
      if (!Number.isFinite(re)) return;
      still[re] = true;
      if (this.#shown[re] || this.#heldRe[re]) return;
      this.#shown[re] = { kind: "inquiry", q: inquiryShape(q), state: signal("open"), status: signal("") };
      this.#push(this.#shown[re]);
    });
    // closed elsewhere (another client answered, or it timed out): the card goes; one answered here stays
    Object.keys(this.#shown).forEach((re) => {
      if (still[re] || this.#heldRe[re]) return;
      this.#remove(this.#shown[re]);
      delete this.#shown[re];
    });
  }

  /** The open question after the one gone to last, from the first again with `around`; null past the last one. */
  nextAsk(around) {
    const list = this.asks.peek(), at = list.findIndex((e) => e.q.re === this.#gone);
    const next = list[at + 1] || (around ? list[0] : null) || null;
    this.#gone = next === null ? null : next.q.re;
    return next;
  }

  /** The person answers inquiry card `e` with `text` (shown as `shownAs`), in the chat: a message
   *  whose `re` is the question's (#1260). The card is kept over a redraw from the moment it is
   *  sent: the call it wakes can redraw before the answer returns. */
  answer(e, text, shownAs = text) {
    if (e.state.peek() !== "open") return;
    const re = e.q.re;
    e.state.value = "sending";
    e.said = text;
    if (!this.#answered.includes(e)) this.#answered.push(e);
    this.#heldRe[re] = true;
    this.#call({ type: "send", text: text, client_id: this.me, re: re }).then((r) => {
      if (this.disposed) return;
      if (r && typeof r.error === "string") {
        // another screen's answer came first: the card goes with its question, and a line says so
        const late = r.reason === "not_found" && r.arg === "re";
        batch(() => {
          e.status.value = late ? "" : "✕ " + r.error;
          e.state.value = "open";
        });
        const i = this.#answered.indexOf(e);
        if (i >= 0) this.#answered.splice(i, 1);
        delete this.#heldRe[re];
        if (late) {
          this.#notice("✕ already answered elsewhere: your answer “" + shownAs + "” was not taken", "warn");
          this.#inquiries();
        }
        return;
      }
      batch(() => {
        e.state.value = "answered";
        e.status.value = "✓ you answered: " + shownAs;
      });
      this.#inquiries();
    });
  }
  /** A typed answer: sent when it holds text. */
  answerTyped(e, typed) {
    const v = String(typed).trim();
    if (v) this.answer(e, v);
  }
  /** The picks of a several-choice question: sent when there is one. */
  answerPicked(e, values) {
    if (values.length) this.answer(e, values.join(", "));
  }

  // the person's text of a stored row, whole where `texts` holds it (a queued send settles by it
  // while its ack is not here yet)
  #rowPerson(r, texts) {
    return r.role === "user" ? personText(bodyOf(r, texts), writerOf(r, this.id), this.id).text : null;
  }

  // THE STORED ROWS ARE READ AND DRAWN ONE TIME AT ONCE (#1520), in the order it was asked for: `job` begins when the one
  // before it ended, at once when none runs
  #inLine(job) {
    const p = this.#last === null ? job() : this.#last.then(job);
    const end = () => {
      if (this.#last === last) this.#last = null;
    };
    const last = (this.#last = p.then(end, end));
    return p;
  }
  // the new rows, once the reading that runs is over: whoever asks until that one begins asks for the same one
  #look() {
    if (this.#waits !== null) return this.#waits;
    let begun = false, p = null;
    p = this.#inLine(() => {
      begun = true;
      if (this.#waits === p) this.#waits = null;
      return this.#newRows();
    });
    if (!begun) this.#waits = p;
    return p;
  }
  #draw(keep, part, named) {
    return this.#inLine(() => this.#drawHistory(keep, part, named));
  }

  // rows after the last seen: embed cards and the checker's reports arrive as rows, not events
  async #newRows() {
    if (this.disposed) return;
    const m = this.model, held = this.#held;
    const read = (a) => this.#call(Object.assign({ type: "history" }, a)).catch(() => null);
    const rowsOf = (h) => (h && Array.isArray(h.rows) ? h.rows : []);
    // what asked for a drawing before this read is answered by it; what asks after it waits for the next one
    let stale = m.stale;
    m.stale = false;
    const newer = m.lastRow > 0 || held !== null ? await read({ after: m.lastRow }) : null;
    if (this.disposed) return;
    let fresh = rowsOf(newer);
    // the rows held and these are the newest of the chat; else all of them are read: now, or by the drawing below
    const known = this.#held === held ? this.st.cmJoined(held, newer, this.#keepRows + (m.following ? 0 : fresh.length)) : null;
    let page = null;
    if (known === null) {
      this.#held = null;
      // another count of rows than was known: what is drawn may be wrong
      if (held !== null && newer && typeof newer.total === "number") stale = true;
      if (fresh.length === 0) {
        page = await read({ limit: this.#keepRows });
        if (this.disposed) return;
        fresh = rowsOf(page).filter((r) => typeof r.id === "number" && r.id > m.lastRow);
      }
    } else this.#held = known;
    // scrolled up, the rows the person reads stay: none leaves the top for a new one
    if (!m.following) this.#keepRows += fresh.length;
    // the running cost the head shows until the rows are drawn (a redraw below reads it again)
    const cost = { cost: m.cost, costRow: m.costRow, used: m.used, usedRow: m.usedRow, sent: m.sent };
    // the rows read settle the queued sends they hold; the person's messages are drawn from the history
    const came = this.st.cmSeen(m, fresh, (r) => this.#rowPerson(r), this.id);
    this.#landing.push(...came);
    if (came.length > 0) stale = true;
    this.#ran(fresh, null);
    // the answer of a card answered here is stored: it is drawn as a message, and the card goes
    if (answersIn(fresh, this.id).some((re) => this.#answered.some((e) => e.q.re === re))) stale = true;
    fresh.forEach((r) => {
      if (r.kind === "embed" || r.kind === "unembed") {
        const have = this.entries.peek().find((e) => e.kind === "card" && e.agent === str(r, "head"));
        if (r.kind === "unembed") {
          if (have) this.#remove(have);
        } else if (!have) {
          const e = this.#push(this.#entryOf({ kind: "card", agent: str(r, "head") }));
          this.#stored.set("card " + e.agent, { entry: e, says: e.agent });
        }
      } else if (MALFORMED.test(str(r, "head"))) this.#push({ kind: "report", text: str(r, "head").slice(str(r, "head").search(MALFORMED)) });
    });
    // the answer row of a call that streamed is stored: its live text (a call form's raw text
    // among it) gives way to the row as drawn. A pass that broke or was stopped ends in a row of its
    // own kind, and no event comes after it (#1327)
    // a fold may be a rewind's (another view's, an agent's): the rows it set aside leave the transcript (#1355).
    // Every answer's row is drawn, whichever passes ended meanwhile: one read may hold the row of an
    // earlier answer only, the next one the last's
    const answers = fresh.some((r) => r.role === "assistant");
    if (answers && this.#streamed) this.#early = true;
    if (answers || fresh.some((r) => r.kind === "error" || r.kind === "stopped" || r.kind === "fold")) {
      this.#settling = false;
      stale = true;
    }
    // tool calls and their replies are rows, not events: a run that ended is drawn from the stored rows;
    // the head (the running cost the rows carry) is drawn with them, so a pass's cost shows on its
    // row and in the total at once (#970)
    if (stale || m.stale || fresh.some((r) => r.kind !== "notice" && toolOf(String(r.role || ""), typeof r.head === "string" ? r.head : "", writerOf(r, this.id) === this.id) !== null)) {
      Object.assign(m, cost);
      await this.#drawHistory(this.#keepRows, false, null, known, page);
      return;
    }
    this.#bump();
    // while a job of the chat's runs, a row it wrote that is cut short may hold the job's end past
    // its head (a `late` row holds it on its second line): the rows' whole texts are read (#1290)
    if (Object.keys(m.jobs).length > 0 && fresh.some((r) => ownCut(r, this.id))) {
      const head = await readHead((p) => this.#call(p).catch(() => null), 200, firstId(fresh));
      if (this.disposed) return;
      this.#ran(fresh, textsOf(head));
    }
  }
  #soon() {
    if (this.#timer) return;
    this.#timer = this.clock.setTimeout(() => {
      this.#timer = null;
      this.#followStatus().then(() => {
        if (this.disposed) return;
        this.#inquiries();
        this.#look();
      });
    }, 250);
  }
  #rowsSoon() {
    if (this.#rowTimer) return;
    this.#rowTimer = this.clock.setTimeout(() => {
      this.#rowTimer = null;
      this.#look();
    }, 60);
  }

  /** THE PAGE'S RECONNECT (#1244): the socket came back or live events were dropped: whatever the
   *  view held of a running call is not known, rows may be missing; it reads all of it again. The whole
   *  texts read before stay, where the rows read now are of the same store (`sameStore`). */
  resync() {
    if (this.disposed) return;
    // what the page's file list said of the paths is asked again by the next drawing
    this.#stats.clear();
    this.#held = null;
    // a reading that is out may never be answered: the next one does not wait for it
    this.#last = null;
    this.#waits = null;
    this.st.cmLost(this.model);
    this.#bump();
    this.#readRuns();
    this.#again();
    this.#stillWhile(this.#followStatus().then((runs) => {
      if (this.disposed) return;
      // the call that drew live here ended meanwhile (another may run by now): its answer is a stored row
      if (runs !== undefined && runs !== this.#pass) {
        this.#written();
        this.#live = [];
        this.#drafts = {};
        this.#streamed = false;
      }
      return Promise.all([this.#inquiries(), this.#look()]);
    }));
  }

  // what the chat runs on, from its reflect
  #runsOn(rf) {
    const w = rf && rf.context_window;
    this.model.about = { backend: str(rf, "backend"), model: str(rf, "model"), window: typeof w === "number" ? w : 0, setup: str(rf, "setup_aibackend_id") !== "", robot: rf && rf.ui ? str(rf.ui, "robot") : "" };
    this.#bump();
  }
  // the chat's record changed: its line may
  async #again() {
    const rf = await this.agent.reflect().catch(() => null);
    if (!this.disposed && rf && str(rf, "id")) this.#runsOn(rf);
  }

  // THE COMPOSER
  /** The composer holds `text` (the model keeps it while the view is away). */
  typed(text) {
    if (this.model.draft === text) return;
    this.model.draft = text;
    this.#bump();
  }
  /** The send button: it sends while the composer holds text; with none it stops a running call. */
  press() {
    if (this.st.cmSendAction(this.model.draft, this.model.inflight !== null) === "stop") this.stop();
    else this.submit();
  }
  /** Send the composer's text (`force`: cut the reply in flight, #1103). The ack names the stored
   *  row: the send settles when that row is read (it may be read already, or while this view is not
   *  mounted: the model holds the entry). */
  submit(force) {
    const m = this.model, st = this.st;
    const typed = m.draft.trim();
    if (!typed) return;
    m.draft = "";
    if (typed === "/setup") return this.setup();
    this.#told = [];
    st.cmFollow(m);
    this.scrollTo.value = { end: true };
    const q = st.cmQueue(m, typed);
    this.#bump();
    this.#call(sendArgs(typed, this.me, force === true))
      .then((r) => {
        if (r && typeof r.error === "string") {
          const why = "✕ " + r.error + (typeof r.hint === "string" && r.hint ? " — " + r.hint : "");
          // the socket closed before the ack: it may have come; the rows read next say (`#drawHistory`)
          if (r.reason === "transport_error") q.cut = why;
          else this.#returned(q, why);
          return;
        }
        const settled = st.cmAcked(m, q, r ? r.re : undefined);
        if (this.disposed) return;
        // the stored row is read now (or drawn again) whatever the agent is doing: no event may come
        if (settled) {
          if (!this.entries.peek().some((e) => e.row === r.re)) this.#landing.push(q);
          m.stale = true;
          this.#bump();
        }
        this.#rowsSoon();
      })
      .catch((e) => this.#returned(q, "✕ " + e.message));
  }
  // send `q` never came: its text is back in the composer (the model's, a gone view's too), with the reason
  #returned(q, why) {
    this.st.cmReturned(this.model, q);
    if (this.disposed) return;
    this.#notice(why, "error");
    this.#bump();
  }
  stop() {
    this.#call({ type: "stop" });
  }
  /** "Send now" on a message that waits (#1354): the running answer is stopped, and the call after it
   *  reads everything that waits. The part being written names that answer: one that ended meanwhile
   *  is not stopped, nor is the next. */
  sendWaiting() {
    const m = this.model;
    if (!this.st.cmCuts(m)) return;
    const part = Object.keys(this.#drafts).pop(), since = m.since;
    this.#call(part === undefined ? { type: "stop" } : { type: "stop", stream_id: part }).then((r) => {
      if (this.disposed || !r || r.stopped === true) return;
      // nothing was stopped: the same answer may write another part by now
      m.cut = 0;
      if (typeof r.error === "string") this.#notice("✕ " + r.error, "error");
      else if (m.since === since && Object.keys(this.#drafts).some((k) => k !== part)) this.sendWaiting();
    });
  }
  /** Escape stops this view's running call; true when it did. */
  escape() {
    if (!this.model.inflight) return false;
    this.stop();
    return true;
  }
  /** The chat's setup, in the chat: its questions come as any other (#1474). */
  setup() {
    this.st.cmFollow(this.model);
    this.scrollTo.value = { end: true };
    this.#bump();
    this.#call({ type: "setup" }).then((r) => {
      if (!this.disposed && r && typeof r.error === "string") this.#notice("✕ " + r.error, "error");
    });
  }
  /** A new thread: nothing is deleted, the earlier one stays recallable. */
  clear() {
    this.#call({ type: "context_clear", why: "cleared from the chat" }).then((r) => {
      if (this.disposed) return;
      if (r && typeof r.error === "string") this.#notice("✕ " + r.error, "error");
      else this.#notice("— cleared: a new thread starts here (the earlier one is kept, recall pages back) —");
    });
  }

  /** BACK TO A MESSAGE (#1355), entry `e`'s row: the conversation goes back to it in place. A running
   *  answer is stopped, then ONE `context_fold` from the first row of the model's view after it sets
   *  aside what comes after; the request up to the message stays as it was sent. The rows are read
   *  first: a message the model reads only inside a fold is refused here, with the nearest that work. */
  async rewind(e) {
    const m = this.model, st = this.st;
    const call = (p) => this.#call(p).catch(() => null);
    const refused = (r) => {
      if (!this.disposed) this.#notice(r && typeof r.error === "string" ? "✕ " + r.error : "✕ the chat did not answer", "error");
    };
    if (m.running || m.inflight) {
      const stopped = await call({ type: "stop" });
      if (this.disposed) return;
      if (!stopped || typeof stopped.error === "string") return refused(stopped);
    }
    const tl = await historyTail(call, this.#keepRows);
    if (this.disposed) return;
    if (tl.failed) return refused(null);
    const folds = st.foldsOf(tl.rows.some((r) => r.kind === "fold") ? await readHead(call, 200, firstId(tl.rows)) : []);
    if (this.disposed) return;
    const plan = st.rewindFrom(tl.rows, folds, e.row);
    if (plan === null || (plan.tries && plan.tries.length === 0)) {
      this.#notice(st.REWIND_NONE, "error");
      return;
    }
    if (!plan.tries) {
      this.#notice(st.rewindInside(plan, (id) => st.rowSaid(tl.rows.find((r) => r.id === id))), "error");
      return;
    }
    let r = null;
    for (const from of plan.tries) {
      r = await call({ type: "context_fold", from: from, summary: st.REWIND_TEXT });
      if (this.disposed) return;
      // an answer asked again that left the view is no row of it: the next one is the first after the message
      if (!(r && r.reason === "bad_arg" && r.arg === "from")) break;
    }
    if (!r || typeof r.folded !== "number") return refused(r);
    await this.#draw(this.#keepRows);
  }
  /** The line of a rewind's rows, entry `e`: a press shows what was set aside, read from the chat
   *  (`history {fold}`: the fold's members; an earlier rewind among them is a line of its own); a
   *  second press hides it. */
  async aside(e) {
    if (e.open.peek()) {
      e.open.value = false;
      return;
    }
    if (e.inner.peek() === null) {
      const rows = await foldRows((p) => this.#call(p).catch(() => null), e.fold);
      if (this.disposed) return;
      if (rows === null) {
        this.#notice("✕ the chat did not answer", "error");
        return;
      }
      const w = this.#whole, folds = new Map(w.folds);
      folds.delete(e.fold);
      e.inner.value = shapeRows(this.st.rewound(rows, folds), w.thoughts, w.texts, this.id, this.st.passCost, this.model.said).map((it) => {
        const x = this.#entryOf(it);
        // what was set aside is read, not gone back to
        delete x.row;
        if (x.kind === "tools") x.rev = signal(0);
        if (x.kind === "aside") this.#asideNew(x);
        return x;
      });
    }
    e.open.value = true;
  }

  // FOLLOWING (#1242): at the last message new rows keep the view at the end; scrolled up they do not
  scrolled(top, height, client) {
    this.st.cmScrolled(this.model, top, height, client);
    this.#bump();
  }
  /** The reader opened or closed something in the view: it stays where it is. */
  stay(top, height, client) {
    this.st.cmStay(this.model, top, height, client);
    this.#bump();
  }
  /** The down control: back to the end, following again. */
  down() {
    this.st.cmFollow(this.model);
    this.scrollTo.value = { end: true };
    this.#bump();
  }

  // WHAT THE CHAT'S OWN CALLS RUN (#1290): its jobs and monitors come from its own calls (their
  // replies and its jobs' end messages, in the rows read: `runsOf`, `cmRan`), each with the agent
  // the call went to; rows that change it read that agent's rows of them again. What a row said is taken once (`ran`);
  // with one not taken yet, the rows after it are taken again, so it is always in order
  #ran(rows, texts) {
    const m = this.model, at = rows.findIndex((r) => runsIn(r, this.id) && readRow(r, bodyOf(r, texts), this.id, m.said).ran !== true);
    if (at < 0) return;
    const from = rows.slice(at), facts = runsOf(from, texts, this.id, m.said);
    from.forEach((r) => {
      if (runsIn(r, this.id)) readRow(r, bodyOf(r, texts), this.id, m.said).ran = true;
    });
    if (this.st.cmRan(m, facts)) this.#runsMoved();
  }
  #runsMoved() {
    this.#bump();
    this.#runsLeft();
    this.#readRuns();
  }
  // the list closes when the chat runs nothing
  #runsLeft() {
    if (this.st.runsText(this.model) === "") this.runsOpen.value = false;
  }
  // each job's own row (`status {job_id}`) and the `monitors` of each agent a monitor was filed on,
  // read as the page's leg from the agent the call went to: a row that says one ended takes it off,
  // and the open list draws them. Read when what the chat runs changed, when the view mounts, when
  // the list opens and on a reconnect, never on a timer; none while the page offers no reads of them.
  #readRuns() {
    const pg = this.page, m = this.model, st = this.st, my = ++this.#runsSeq;
    const jobs = Object.keys(m.jobs), on = {};
    Object.keys(m.monitors).forEach((k) => {
      on[m.monitors[k].target] = true;
    });
    if (typeof pg.jobs !== "function" || typeof pg.monitors !== "function" || jobs.length + Object.keys(on).length === 0) {
      this.#runRows.value = { jobs: {}, monitors: {} };
      this.#runsLeft();
      return;
    }
    const read = (p, k) => Promise.resolve(p).then((r) => [k, r], () => [k, null]);
    Promise.all([Promise.all(jobs.map((k) => read(pg.jobs(m.jobs[k], Number(k)), k))), Promise.all(Object.keys(on).map((t) => read(pg.monitors(t), t)))]).then(([js, ms]) => {
      if (this.disposed || my !== this.#runsSeq) return;
      const rows = { jobs: {}, monitors: {} };
      js.forEach(([k, r]) => {
        const row = st.cmJobRow(m, Number(k), r);
        if (row !== null && m.jobs[k] !== undefined) rows.jobs[k] = row;
      });
      ms.forEach(([t, r]) => Object.assign(rows.monitors, st.cmMonitorRows(m, t, r)));
      batch(() => {
        this.#runRows.value = rows;
        this.#bump();
        this.#runsLeft();
      });
    });
  }
  /** The head's count: a press opens the list of the jobs and monitors the chat's own calls run (each
   *  read again where it runs), a second closes it. */
  toggleRuns() {
    if (this.st.runsText(this.model) === "") return;
    const open = !this.runsOpen.peek();
    this.runsOpen.value = open;
    if (open) this.#readRuns();
  }

  /** The ✕ of embedded agent `agent`'s card (#339): the chat's own `unembed` takes the card out, whether
   *  the agent lives or was deleted; the agent is never touched. The card goes when the stored row is read;
   *  a refusal is said. */
  removeCard(agent) {
    const no = (why) => {
      if (!this.disposed) this.#notice("✕ " + why, "error");
    };
    this.#call({ type: "unembed", id: agent })
      .then((r) => {
        if (r && typeof r.error === "string") no(r.error + (typeof r.hint === "string" && r.hint ? " — " + r.hint : ""));
        else if (!this.disposed) this.#rowsSoon();
      })
      .catch((e) => no(e && e.message ? e.message : e));
  }

  /** Mount embedded agent `agent`'s own renderer in `el` (the page's); returns its unmount. */
  mountCard(agent, el) {
    return this.page.mount(agent, el);
  }

  // what the page's file list said of each path an answer names, as it was written: asked once a path for the
  // life of this view, and again after a reconnect (#1374)
  #stats = new Map();

  /** Is each of `paths` (as written in an answer) a file or a folder the page's file list names: one
   *  `{path, size, dir}` (the project path) or null per path. A page with no such service knows none. */
  statPaths(paths) {
    const page = this.page;
    if (!page || typeof page.stat !== "function") return Promise.resolve(paths.map(() => null));
    const ask = paths.filter((p) => !this.#stats.has(p));
    if (ask.length > 0) {
      const got = Promise.resolve().then(() => page.stat(ask)).then((r) => (Array.isArray(r) ? r : []), () => []);
      ask.forEach((p, i) => this.#stats.set(p, got.then((r) => r[i] || null)));
    }
    return Promise.all(paths.map((p) => this.#stats.get(p)));
  }

  /** The picture file at project path `path` for a card: `{url, free()}`, or null (no such service on this page, no
   *  picture, not read). The caller frees it when the picture leaves. */
  picture(path) {
    const page = this.page;
    if (!page || typeof page.picture !== "function") return Promise.resolve(null);
    return Promise.resolve().then(() => page.picture(path)).then((r) => r || null, () => null);
  }

  /** Open a file or a folder of the page's file list (`{path, dir?, among?, line?}`): the page's to do, on the person's click. */
  openPath(target) {
    try {
      this.page.open(target);
    } catch (err) {
      this.#notice("✕ " + (err && err.message ? err.message : err), "report warn");
    }
  }

  // the whole rows after row `from`: a stored row never changes, so only those not read before are asked for (the
  // model keeps them, so a chat opened again reads what is new)
  async #wholeRows(from) {
    const m = this.model, had = m.whole;
    let all = true;
    const read = (a, to) =>
      readHead(async (p) => {
        const r = await this.#call(p).catch(() => null);
        if (!r || !Array.isArray(r.rows)) all = false;
        return r;
      }, 200, a, to);
    const [older, newer] = await Promise.all([had !== null && from < had.from ? read(from, had.from) : [], read(had !== null ? had.last : from)]);
    const whole = older.concat(had !== null ? had.rows : [], newer);
    if (all && whole.length > 0) m.whole = { from: had !== null ? Math.min(from, had.from) : from, last: whole.reduce((n, r) => (r.id > n ? r.id : n), from), rows: whole };
    return whole;
  }

  // the transcript from the stored rows: the newest `keep`, their kept thoughts and whole texts. `part`: the rest
  // is drawn next; `named`: drawn once it is known what the chat is called; `known`: those rows, where they are held
  // ({rows, total}); `page`: the answer to the first read of them, where it came already
  async #drawHistory(keep, part = false, named = null, known = null, page = null) {
    const m = this.model, st = this.st, my = ++this.#drawings;
    if (!part) this.#keepRows = keep;
    if (known === null && page === null) m.stale = false;
    // the sends the socket cut before this read: its rows say whether they came
    const cut = m.queued.filter((q) => q.cut !== undefined);
    const tl = known !== null ? { rows: known.rows, earlier: known.total - known.rows.length, lastId: known.rows.reduce((n, r) => Math.max(n, r.id), 0), failed: false } : await historyTail(async (p) => {
      const first = page;
      page = null;
      return first !== null ? first : this.#call(p);
    }, keep);
    if (this.disposed) return false;
    // a read that failed keeps what is drawn; the next event or reconnect reads the rows again
    if (tl.failed) {
      m.stale = true;
      if (this.entries.peek().length > 0) {
        this.earlier.value = { n: this.earlier.peek().n, disabled: false };
        return true;
      }
    }
    // rows read again: the whole ones read before are theirs, or none
    if (known === null && !tl.failed && m.whole !== null && !sameStore(m.whole.rows, tl.rows)) m.whole = null;
    // a fold among them: the whole rows say what it holds and who made it (#1355)
    const head = lacksWhole(tl.rows, m.whole) ? await this.#wholeRows(firstId(tl.rows)) : m.whole !== null ? m.whole.rows : [];
    if (named !== null) await named;
    if (this.disposed) return false;
    // a drawing that began later is done: these rows are the older ones
    if (my < this.#drawn) return true;
    this.#drawn = my;
    this.#held = tl.failed ? null : { rows: tl.rows, total: tl.rows.length + tl.earlier };
    const texts = textsOf(head);
    // the rows read settle the queued sends they hold (their stored rows are drawn below), and say
    // what the chat's own calls run, from their whole texts where read
    this.#landing.push(...st.cmSeen(m, tl.rows, (r) => this.#rowPerson(r, texts), this.id));
    this.#ran(tl.rows, texts);
    // the running call keeps what it drew live: its rows are not stored yet
    const list = this.entries.peek();
    const kept = this.#live.filter((e) => list.includes(e));
    // a card answered here goes once its answer is among the rows drawn (`#heldRe` keeps it from being asked again)
    const answers = answersIn(tl.rows, this.id);
    this.#answered = this.#answered.filter((e) => {
      if (!answers.includes(e.q.re)) return true;
      delete this.#shown[e.q.re];
      return false;
    });
    const open = Object.keys(this.#shown)
      .map((re) => this.#shown[re])
      .filter((e) => !this.#answered.includes(e));
    const first = firstId(tl.rows);
    st.cmDrawn(m, first === undefined ? undefined : first + 1, tl.lastId);
    this.#whole = { folds: st.foldsOf(head), thoughts: thoughtsOf(head), texts: texts };
    const items = shapeRows(st.rewound(tl.rows, this.#whole.folds), this.#whole.thoughts, texts, this.id, st.passCost, m.said);
    m.calls = callsOut(items);
    const stamps = new Map(tl.rows.map((r) => [r.id, obj(r, "attributes").ts]));
    // (the first drawing of a chat holds its last rows only: the others are shaped next)
    if (!part) m.said.forEach((_, id) => stamps.has(id) || m.said.delete(id));
    this.#first = !this.#drew;
    this.#drew ||= !tl.failed;
    // a row newer than these is drawn by a drawing still to come: its message stays in the queue till then
    const next = my < this.#drawings || m.stale || this.#waits !== null;
    this.sent = this.#landing.filter((q) => q.re <= tl.lastId);
    this.#landing = next ? this.#landing.filter((q) => q.re > tl.lastId) : [];
    batch(() => {
      this.entries.value = this.#waitingLast(this.#entriesOf(items, stamps).concat(this.#answered, open, this.#told, kept));
      this.earlier.value = { n: tl.earlier, disabled: false };
      this.#bump();
    });
    this.#first = false;
    this.sent = [];
    if (!tl.failed && !part) cut.filter((q) => m.queued.includes(q)).forEach((q) => this.#returned(q, q.cut));
    return true;
  }
  /** The earlier control: 300 rows more. */
  more() {
    this.earlier.value = { n: this.earlier.peek().n, disabled: true };
    this.#draw(this.#keepRows + 300).catch((e) => {
      if (!this.disposed) this.#notice("✕ " + (e && e.message ? e.message : e), "error");
    });
  }

  // BOOT: the watch, head, history, live snapshot, then the questions
  async #boot() {
    const m = this.model;
    // scrolled up when the view went: its place, held before the rows drawn into the empty dialog read as its end
    const place = m.following ? null : m.scroll;
    this.own(this.agent.on((p) => this.heard(p)));
    // the page's reconnect (#1244); the draft and the queued sends come back drawn from the model
    this.own(this.page.onReconnect(() => this.resync()));
    // the newest messages first, whole: what the person sees of a chat at its end. All of it at once when the
    // view goes back to a place further up
    const named = this.#named(), part = place === null;
    const drawn = this.#draw(part ? OPEN_ROWS : 300, part, named);
    await named;
    if (!(await drawn)) return;
    // what the chat's own calls run, as the model kept it: read where it runs (unless the rows drawn
    // changed it, which read it already)
    if (this.#runsSeq === 0) this.#readRuns();
    if (place !== null) {
      m.following = false;
      m.scroll = place;
      this.scrollTo.value = { top: place };
      this.#bump();
    }
    const snap = await this.#call({ type: "status", client_id: this.me });
    if (this.disposed) return;
    if (snap && typeof snap === "object") {
      const cur = obj(snap, "current");
      m.running = Object.keys(cur).length > 0;
      this.#runs(cur.started_at);
      this.#pass = str(cur, "send_id");
      if (m.running && cur.is_mine !== true && str(cur, "phase")) this.#phase(str(cur, "phase"));
      if (cur.is_mine === true) {
        // the message it answers is a stored row, drawn above (#1310)
        if (str(cur, "text_so_far")) this.#live.push(this.#push({ kind: "msg", role: "assistant", text: str(cur, "text_so_far"), meta: "", muted: false, cost: "", partial: true }));
        m.inflight = { sendId: str(cur, "send_id") };
        this.#phase(str(cur, "phase") || "thinking");
      }
      this.#bump();
    }
    await Promise.all([this.#inquiries(), part && this.earlier.peek().n > 0 ? this.#draw(300) : null]);
  }
  // what the chat says of itself: its name, what it runs on, its line
  async #named() {
    const m = this.model, rf = await this.agent.reflect();
    if (this.disposed) return;
    this.name.value = str(rf, "display_name") || str(rf, "id") || this.id;
    this.#runsOn(rf);
    // its record changes are its parent's events, where the page may watch the parent
    if (str(rf, "parent_id") && typeof this.page.watch === "function")
      this.own(this.page.watch(str(rf, "parent_id"), (ev) => {
        if (ev && ev.type === "agent_updated" && ev.id === this.id) this.#again();
      }));
    const ln = obj(rf, "line_summary");
    if (typeof ln.text === "string" && typeof ln.ts === "number") {
      m.line = { text: ln.text, ts: ln.ts };
      this.#bump();
    }
    if (!str(rf, "provider_id") && !str(rf, "setup_aibackend_id")) this.#notice("No model set", "warn");
  }
}

// WHAT MOVES WHEN THE TRANSCRIPT IS DRAWN AGAIN: the entries of `list` that came at its end, each with the class
// it enters by ("": it takes the place of one the person sees already, so it does not enter). An entry not
// named was there before, or is an older one. `had`: drawn before; `gone`: the entries that left in the same
// update; `redrawn`: the entries that draw a row again; `sent`: the person's queued messages that are
// rows now, each known by its row (which may name its sender: the page's own agent)
export function arrivals(list, had, gone, redrawn, sent) {
  const out = new Map();
  const live = (e) => e.live === true || e.partial === true;
  const answer = (e) => e.kind === "msg" && e.role === "assistant" && !e.meta;
  // new rows come after the last row that was there; what is always drawn under the rows marks no end
  const told = (e) => e.kind === "notice" || e.kind === "report";
  const under = (e) => live(e) || e.kind === "inquiry" || told(e) || (e.waits !== undefined && e.waits.peek());
  let from = list.length;
  while (from > 0 && (!had(list[from - 1]) || under(list[from - 1]))) from--;
  const fresh = list.slice(from).filter((e) => !had(e) && !redrawn.has(e));
  // an answer drawn live is drawn again from its rows: its words, its thought, and with no words its calls
  const drewLive = gone.some(live) || list.some((e) => had(e) && live(e));
  let calls = gone.filter((e) => live(e) && answer(e)).length - fresh.filter((e) => !live(e) && answer(e)).length;
  const flat = (t) => t.replace(/\n/g, " ").trim();
  const mine = sent.slice(), answers = gone.filter((e) => e.kind === "inquiry" && e.state.peek() === "answered");
  const taken = (from, is) => {
    const i = from.findIndex(is);
    if (i >= 0) from.splice(i, 1);
    return i >= 0;
  };
  fresh.forEach((e) => {
    let cls = "m-in";
    if (live(e)) cls = "m-in";
    else if (drewLive && (answer(e) || e.kind === "think")) cls = "";
    else if (e.kind === "tools" && calls > 0) {
      calls--;
      cls = "";
    } else if (told(e) && gone.some((g) => g.kind === e.kind && g.text === e.text)) cls = "";
    else if (e.kind === "msg" && e.role === "user" && !e.muted) {
      // my message leaves the queue for its place; one that waits stays as faded as it was
      if (taken(mine, (q) => q.re === e.row)) cls = e.waits !== undefined && e.waits.peek() ? "m-place" : "m-solid";
      else if (taken(answers, (g) => flat(g.said) === flat(e.text))) cls = "";
    } else if (e.kind === "inquiry") cls = "m-ask";
    else if (e.kind === "card") cls = "m-show";
    out.set(e, cls);
  });
  return out;
}
// a call's reply that says the call failed: its body is an object with an `error`
export function failedReply(text) {
  const m = /(?:^|\n|\]\s?)(\{\s*"[\s\S]*)$/.exec(text);
  if (!m) return false;
  const e = jsonEnd(m[1], 0);
  try {
    const v = JSON.parse(m[1].slice(0, e < 0 ? undefined : e));
    return v.error !== undefined && v.error !== null;
  } catch (err) {
    // cut short: its first key says it
    return /^\{\s*"error"\s*:/.test(m[1]);
  }
}
// THE MOTIONS: each is a class and the keyframes of the same name, set when a node is made or changes, and taken
// off when it has played (a node moved or shown again plays its class again). Transform and opacity only: the
// height of the conversation never moves for it, and nothing waits for one.
const MOTIONS = ["m-in", "m-sent", "m-solid", "m-place", "m-ask", "m-show", "m-open", "m-done", "m-fail", "m-pop"];

// THE VIEW: the frame's markup, drawn from the VM by a few effects; the transcript keeps one node
// per entry (its DOM cache), so a redraw moves nothing that stays and a live part keeps its node.
export function render(root, vm) {
  const $ = (id) => root.getElementById(id);
  let pressed = false;
  const glide = glider($("dialog"), vm.st, () => pressed, () => hand());
  const dialog = $("dialog"), statusEl = $("livestatus"), down = $("down"), queue = $("queue"), text = $("text");
  const el = (tag, cls, txt) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (txt !== undefined) e.textContent = txt;
    return e;
  };
  // MOTION: `node` plays `cls`, unless what is drawn is no news (`vm.still`)
  const play = (node, cls) => {
    if (!vm.still) node.classList.add(cls);
  };
  const played = (ev) => {
    if (MOTIONS.includes(ev.animationName)) ev.target.classList.remove(ev.animationName);
  };
  ["animationend", "animationcancel"].forEach((k) => root.addEventListener(k, played));
  // shown or hidden at once; shown, it fades in
  const shown = (node, on) => {
    if (on && node.hidden) play(node, "m-show");
    node.hidden = !on;
  };
  // the entry being made came just now: what it draws later (its file buttons, its pictures) fades in
  let fresh = false;
  // an agent's words, drawn as the Markdown and the math they are written in (#1353); `texts`
  // keeps each as it was written, for a copy
  const texts = new WeakMap();
  const chip = (c) => { c.dataset.part = "code"; };
  // `sites` (a finished answer's): each element that holds a file path, with the paths found in it (#1374)
  const drawText = (node, txt, sites) => {
    const hooks = sites ? { code: chip, path: (e, found) => { sites.push({ e: e, found: found }); } } : { code: chip };
    const had = texts.get(node);
    if (had && had.txt === txt) return;
    // one that grew is read and drawn on from where it changed
    const ast = parseMarkdown(txt, had && had.ast), md = renderMarkdown(ast, document, hooks, had && had.md);
    if (!had) node.appendChild(md);
    texts.set(node, { md, txt, ast });
  };
  // WHAT IS BEING WRITTEN IS DRAWN ONCE A FRAME (#1520), however many pieces came: `soon` draws in the next one (a hidden
  // page has none until it is seen again, and then it draws before it is), `now` at once, as where there are no frames
  const paced = (draw) => {
    let frame = null;
    const off = () => {
      if (frame !== null) cancelAnimationFrame(frame);
      frame = null;
    };
    const now = () => {
      off();
      draw();
    };
    return {
      now,
      off,
      soon: () => {
        if (typeof requestAnimationFrame !== "function") draw();
        else if (frame === null) frame = requestAnimationFrame(() => {
          frame = null;
          draw();
        });
      },
    };
  };
  // THE FILES AN ANSWER NAMES (#1374): a path in an agent's finished answer that the page's own file list names gets
  // an Open button beside it (a folder too: it opens in the file list), a code block a row of them under its text, and
  // an answer that names two files or more a card of them under it. The paths are found as the text is drawn and
  // asked of the page (`vm.statPaths`); the stored text stays as it is, and a copy leaves the buttons out (`unread`).
  // Anything the list does not name stays plain text. Nothing opens but on a click. A path written with a line
  // (`run.py:42`) opens at it, from the card at the first line the answer names for that file.
  const putAfter = (e, n) => {
    const p = e.parentNode, kids = p.childNodes || p.children;
    p.insertBefore(n, kids[Array.prototype.indexOf.call(kids, e) + 1] || null);
  };
  const lastName = (p) => p.slice(p.lastIndexOf("/") + 1);
  // THE CARD'S SMALL PICTURES: a picture file of the card (`st.picture`: the page says it is one, and small enough) is
  // read when the card comes into view and drawn in its button in place of its name; when the card leaves, the picture
  // goes and its bytes are freed. At most `CARD_PICTURES` a card; the files past them, and what could not be read, keep
  // their names. What ends with a bubble (its card's watch, its pictures) is kept by the bubble's node (`ended`).
  const ended = new WeakMap();
  const smallPicture = (b, st, soft) => {
    const name = b.textContent;
    let seen = false, turn = 0, pic = null;
    const clear = () => {
      if (!pic) return;
      pic.free();
      pic = null;
      b.textContent = name;
      b.classList.remove("pic");
    };
    return (on) => {
      if (on === seen) return;
      seen = on;
      const t = ++turn;
      if (!on) return clear();
      vm.picture(st.path).then((p) => {
        if (!p) return;
        // the card left meanwhile
        if (t !== turn) return p.free();
        pic = p;
        const img = el("img", soft ? "files-thumb m-show" : "files-thumb");
        img.dataset.part = "files-thumb";
        img.alt = name;
        // bytes the browser cannot draw: the name again
        img.onerror = () => { if (t === turn) clear(); };
        img.src = p.url;
        b.textContent = "";
        b.appendChild(img);
        b.classList.add("pic");
      });
    };
  };
  const watchCard = (w, card, shows) => {
    if (!shows.length || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((es) => {
      const on = es[es.length - 1].isIntersecting === true;
      shows.forEach((show) => show(on));
    }, { root: dialog });
    io.observe(card);
    ended.set(w, () => {
      io.disconnect();
      shows.forEach((show) => show(false));
    });
  };
  const fileAt = (st, among, line) => (line === undefined ? { path: st.path, among: among } : { path: st.path, among: among, line: line });
  const openButton = (st, label, among, line, soft) => {
    const b = el("button", soft ? "file-open m-show" : "file-open", label);
    b.type = "button";
    b.dataset.part = "file-open";
    b.dataset.path = st.path;
    b.title = st.dir ? "show this folder in the file list" : "open " + st.path;
    b.onclick = (ev) => {
      if (ev && ev.stopPropagation) ev.stopPropagation();
      vm.openPath(st.dir ? { path: st.path, dir: true } : fileAt(st, among, line));
    };
    return unread(b);
  };
  const drawFiles = (w, m, sites) => {
    const written = [];
    sites.forEach((s) => s.found.forEach((f) => { if (written.indexOf(f.path) < 0) written.push(f.path); }));
    if (!written.length) return;
    const soft = fresh;
    vm.statPaths(written).then((got) => {
      // the bubble went meanwhile
      if (!w.parentNode) return;
      const by = new Map(written.map((p, i) => [p, got[i]]));
      // the files the answer names, each once, in the order of the text: the opened file's previous and next
      const files = [];
      written.forEach((p) => {
        const st = by.get(p);
        if (st && !st.dir && !files.some((x) => x.path === st.path)) files.push(st);
      });
      const among = files.map((st) => st.path);
      const lines = new Map();
      sites.forEach((s) => s.found.forEach((f) => {
        const st = by.get(f.path);
        if (st && f.line !== undefined && !lines.has(st.path)) lines.set(st.path, f.line);
      }));
      sites.forEach((s) => {
        const there = s.found.filter((f) => by.get(f.path));
        if (!there.length) return;
        if (String(s.e.tagName).toLowerCase() === "pre") {
          const row = unread(el("div", "file-row"));
          there.forEach((f) => row.appendChild(openButton(by.get(f.path), "Open: " + (lastName(by.get(f.path).path) || f.path) + (f.line !== undefined ? ":" + f.line : ""), among, f.line, soft)));
          s.e.appendChild(row);
          return;
        }
        let at = s.e;
        there.forEach((f) => {
          const b = openButton(by.get(f.path), "Open", among, f.line, soft);
          putAfter(at, b);
          at = b;
        });
      });
      if (files.length < 2) return;
      const card = el("div", soft ? "files m-show" : "files");
      card.dataset.part = "files-card";
      card.appendChild(el("span", "k", "Files"));
      const shows = [];
      files.forEach((st) => {
        const b = el("button", "files-file", lastName(st.path));
        b.type = "button";
        b.dataset.part = "files-file";
        b.dataset.path = st.path;
        b.title = st.path;
        b.onclick = () => vm.openPath(fileAt(st, among, lines.get(st.path)));
        if (st.picture === true && shows.length < CARD_PICTURES) shows.push(smallPicture(b, st, soft));
        card.appendChild(b);
      });
      putAfter(m, card);
      watchCard(w, card, shows);
    });
  };
  const passCostNode = (tag, cost) => {
    const pc = el(tag, "pass-cost", cost);
    pc.dataset.part = "pass-cost";
    return pc;
  };
  const bubble = (role, txt, meta, muted, cost, done) => {
    const w = el("div", "who " + role + (muted ? " muted" : "")), m = el("div", "msg");
    m.dataset.part = "msg:" + role;
    if (meta) w.appendChild(el("div", "meta", meta));
    // the person's own words, not another agent's
    else if (role === "user" && !muted) w.classList.add("mine");
    w.appendChild(m);
    // a job's end or a late reply is as long as its output: cut as a tool's text is
    if (muted) folded(el, m, txt).forEach((n) => w.appendChild(n));
    // a person's own words stand as they were typed
    else if (role === "assistant" || meta) {
      // an agent's own finished answer: the files it names (not a message another agent sent, not one being written)
      const sites = done && role === "assistant" && !meta ? [] : null;
      drawText(m, txt, sites);
      if (sites && sites.length) drawFiles(w, m, sites);
    } else m.textContent = txt;
    if (cost) w.appendChild(passCostNode("div", cost));
    return w;
  };

  // a message that waits (#1354) is a ghost: faded, with a word and "Send now" under it, until a call reads it
  const waiting = (w, e) => {
    const foot = el("div", "waits"), word = el("span", "", "waiting to be read"), now = el("button", "", "Send now");
    word.dataset.part = "waiting";
    now.dataset.part = "waiting-send";
    now.type = "button";
    now.title = "stop the answer being written; the agent reads this message at once";
    now.onclick = () => vm.sendWaiting();
    foot.append(word, now);
    return effect(() => {
      if (e.waits.value) {
        w.classList.add("ghost");
        if (fresh || w.parentNode) play(foot, "m-show");
        w.appendChild(foot);
      } else {
        w.classList.remove("ghost");
        foot.remove();
      }
    });
  };

  // one node per entry, and what ends with it (its effect, an embedded card's unmount)
  // a stored message's way back to it (#1355): "back to here" under it; pressed, what goes back and
  // what stays is asked first
  const backTo = (w, e) => {
    const b = el("button", "back", "back to here"), ask = el("div", "back-ask"), yes = el("button", "", "Go back"), no = el("button", "", "Cancel");
    b.type = yes.type = no.type = "button";
    b.dataset.part = "rewind";
    ask.dataset.part = "rewind-ask";
    yes.dataset.part = "rewind-yes";
    no.dataset.part = "rewind-no";
    b.title = "take the conversation back to this message";
    ask.append(el("span", "", vm.st.REWIND_ASK), yes, no);
    b.onclick = () => {
      play(ask, "m-open");
      e.asking.value = true;
    };
    no.onclick = () => {
      e.asking.value = false;
    };
    yes.onclick = () => {
      e.asking.value = false;
      vm.rewind(e);
    };
    // a message no call has read yet (#1354) is the last the model will read: nothing to go back from
    return effect(() => {
      const offered = !(e.waits && e.waits.value);
      if (!offered) b.remove();
      else if (b.parentNode !== w) w.appendChild(b);
      if (offered && e.asking.value) w.appendChild(ask);
      else ask.remove();
    });
  };
  // the sender's picture before its name (#1312): the one the page's short agents list draws for that agent; a
  // sender that list has no row for (a person through the page's link agent, a deleted agent, another machine's, the
  // app) and every sender on a page with no list has the placeholder. While the page does not know yet (its list is
  // not up, or has not read its rows) the picture's box stays as it is, empty at first: no placeholder comes and goes
  const senderFace = (w, e) => {
    if (!e.sender || !e.meta) return null;
    const meta = w.children[0], pic = el("span", "pic");
    meta.dataset.part = "sender";
    pic.dataset.part = "sender-face";
    pic.setAttribute("aria-hidden", "true");
    meta.textContent = "";
    meta.append(pic, e.meta);
    if (typeof vm.page.face !== "function") {
      pic.innerHTML = NOBODY;
      return null;
    }
    return effect(() => {
      const f = vm.page.face(e.sender);
      if (f === undefined) return;
      // a chat's is its robot, one still picture of it
      if (f !== null && f.robot !== undefined) {
        if (pic.childElementCount === 0) pic.innerHTML = NOBODY;
        return stand(pic, { skin: f.robot, still: true });
      }
      pic.innerHTML = typeof f === "string" ? f : NOBODY;
    });
  };
  const msgNode = (e) => {
    const r = sentNode(e), off = senderFace(r.node, e);
    return off === null ? r : { node: r.node, off: () => (off(), r.off()) };
  };
  const sentNode = (e) => {
    const w = bubble(e.role, e.live ? "" : e.text, e.meta, e.muted === true, e.cost, !e.live && !e.partial);
    // a finished answer's card of files: its watch and its pictures end with the node
    const card = () => {
      const end = ended.get(w);
      if (end) end();
    };
    if (e.asking) {
      const offs = e.waits ? [waiting(w, e), card] : [card];
      offs.push(backTo(w, e));
      return { node: w, off: () => offs.forEach((f) => f()) };
    }
    if (e.waits) return { node: w, off: waiting(w, e) };
    if (!e.live) return { node: w, off: card };
    const m = w.querySelector(".msg");
    // being written: a quiet mark beside the bubble, gone when its last word is there
    w.classList.add("writes");
    const words = paced(() => drawText(m, e.text.peek()));
    words.now();
    const off = effect(() => {
      e.text.value;
      if (e.busy.value) {
        w.classList.add("live");
        words.soon();
      } else {
        w.classList.remove("live");
        words.now();
      }
      const why = e.notSent.value;
      if (why) {
        m.classList.add("not-sent");
        m.title = "not sent — " + why;
      }
    });
    return { node: w, off: () => (off(), words.off()) };
  };
  // a box opened by its line: what it holds comes in. `fill` puts there what a closed one does not hold (#1520; true: it put
  // something): before it opens by a press; opened in any other way, it is no growth to follow to the end
  const opens = (box, sum, body, fill) => {
    sum.onclick = () => {
      if (box.open) return;
      if (fill) fill();
      play(body, "m-open");
    };
    if (fill) box.addEventListener("toggle", () => {
      if (box.open && fill()) held = dialog.scrollHeight;
    });
  };
  const thinkNode = (e) => {
    const d = el("details", "think" + (e.live ? " live" : "")), tb = el("div", "body", e.live ? "" : e.text);
    d.dataset.part = "think";
    tb.dataset.part = "think-body";
    const sum = el("summary", "", e.live ? "" : "thought · " + e.text.length + " chars" + (e.cut > 0 ? " (+" + e.cut + " cut)" : ""));
    d.append(sum, tb);
    if (!e.live) {
      opens(d, sum, tb);
      return { node: d };
    }
    // while it is written, a closed box holds none of it
    let holds = "";
    const write = () => {
      const t = e.text.peek(), more = holds !== t;
      if (more) tb.textContent = holds = t;
      return more;
    };
    const words = paced(() => { if (d.open || !e.busy.peek()) write(); });
    opens(d, sum, tb, write);
    const written = effect(() => {
      e.text.value;
      if (e.busy.value) words.soon();
      else words.now();
    });
    const off = effect(() => {
      sum.textContent = e.summary.value;
      const busy = e.busy.value;
      if (busy) d.classList.add("live");
      else d.classList.remove("live");
      d.setAttribute("aria-busy", busy ? "true" : "false");
    });
    return { node: d, off: () => (off(), written(), words.off()) };
  };
  const toolsNode = (e) => {
    const box = el("details", "tools"), sum = el("summary"), body = el("div");
    box.dataset.part = "tools";
    box.append(sum, body);
    // a row per call, kept while its call says the same (its text may be opened)
    let rows = [];
    // what its calls sent and were answered is put in their rows once the box is opened
    const fill = () => {
      const empty = rows.filter((r) => !r.full);
      empty.forEach((r) => {
        r.full = true;
        if (r.call.args) r.row.append(...toolText(el, r.call.args));
        if (r.call.reply === null) return;
        const [said, ...rest] = toolText(el, r.call.reply);
        if (failedReply(r.call.reply)) said.classList.add("bad");
        r.row.append(said, ...rest);
      });
      return empty.length > 0;
    };
    opens(box, sum, body, fill);
    const off = effect(() => {
      e.rev.value;
      const title = groupTitle(e);
      sum.textContent = "";
      const tn = el("span", "n", title.n), tv = el("span", "verbs", title.verbs);
      tn.dataset.part = "tools-name";
      tv.dataset.part = "tools-verbs";
      sum.append(tn, tv);
      if (e.cost) sum.appendChild(passCostNode("span", e.cost));
      const had = rows;
      rows = e.calls.map((c, i) => {
        if (had[i] && alike(had[i].call, c)) return had[i];
        const row = el("div", "call");
        row.dataset.part = "tool-call";
        // in a group drawn before: a call that came slides in, one whose reply came is marked, on the group's
        // line while the group is closed
        if (had[i]) {
          if (had[i].call.reply === null && c.reply !== null) play(box.open ? row : sum, failedReply(c.reply) ? "m-fail" : "m-done");
        } else if (had.length > 0 && box.open) play(row, "m-in");
        row.appendChild(el("div", "ct" + (c.reply === null && c.waits ? " run" : ""), (c.target ? c.target + " " : "") + c.verb));
        return { row: row, call: c, full: false };
      });
      if (box.open) fill();
      rows.forEach((r, i) => {
        if (body.children[i] !== r.row) body.insertBefore(r.row, body.children[i] || null);
      });
      while (body.children.length > rows.length) body.children[rows.length].remove();
    });
    return { node: box, off: off };
  };
  // a correction of a broken call: closed as a group of calls is, its text once opened
  const reportNode = (e) => {
    const box = el("details", "tools report"), sum = el("summary"), body = el("div"), row = el("div", "call"), title = reportTitle(e.text);
    box.dataset.part = "report";
    sum.dataset.part = "report-line";
    sum.append(el("span", "n", title.n), el("span", "verbs", title.verbs));
    toolText(el, e.text).forEach((n) => row.appendChild(n));
    body.append(row);
    box.append(sum, body);
    opens(box, sum, body);
    return { node: box };
  };
  // a CARD: the embedded agent drawn by its own renderer, mounted by the page
  const cardNode = (e) => {
    const c = el("div", "card"), head = el("div", "ch"), cb = el("div", "cb");
    c.dataset.agent = e.agent;
    c.dataset.part = "card";
    const x = el("button", "x", "✕");
    x.type = "button";
    x.dataset.part = "card-remove";
    x.title = CARD_REMOVE;
    x.setAttribute("aria-label", CARD_REMOVE);
    x.onclick = () => vm.removeCard(e.agent);
    head.append(el("span", "k", "embedded"), el("span", "id", e.agent), x);
    c.append(head, cb);
    let unmount = null;
    try {
      unmount = vm.mountCard(e.agent, cb);
    } catch (err) {
      cb.append(el("div", "notice error", "✕ " + (err && err.message ? err.message : err)));
    }
    return {
      node: c,
      off: () => {
        try {
          if (typeof unmount === "function") unmount();
        } catch (err) {}
      },
    };
  };
  const inquiryNode = (e) => {
    const q = e.q;
    const card = el("section", "inq"), row = el("div", "row"), st = el("div", "st"), qq = el("div", "q", q.text);
    card.dataset.part = "inquiry";
    qq.dataset.part = "inquiry-question";
    st.dataset.part = "inquiry-status";
    card.dataset.state = "open";
    card.append(el("div", "k", "Question for you"), qq, row, st);
    const controls = [], numbered = [];
    // the options are numbered: while the question has the keyboard, outside its field, the number picks one
    const number = (n) => {
      numbered.push(n);
      n.dataset.n = String(numbered.length);
      return n;
    };
    card.addEventListener("keydown", (ev) => {
      if (ev.target.type === "text" || ev.metaKey || ev.ctrlKey || ev.altKey || !/^[1-9]$/.test(ev.key)) return;
      const n = numbered[Number(ev.key) - 1];
      if (n === undefined) return;
      ev.preventDefault();
      n.click();
    });
    const button = (label, fn, primary) => {
      const b = el("button", primary ? "primary" : "", label);
      b.dataset.part = "inquiry-option";
      b.type = "button";
      b.onclick = fn;
      controls.push(b);
      return b;
    };
    if (q.kind === "confirm") row.append(number(button("Yes", () => vm.answer(e, "yes"), true)), number(button("No", () => vm.answer(e, "no"))));
    else if (q.kind === "single") q.options.forEach((x) => row.append(number(button(x.label, () => vm.answer(e, x.value, x.label)))));
    else if (q.kind === "multi") {
      const picks = [];
      q.options.forEach((x) => {
        const l = el("label"), c = el("input");
        c.type = "checkbox";
        c.value = x.value;
        picks.push(c);
        controls.push(c);
        l.append(c, " " + x.label);
        row.append(number(l));
      });
      row.append(button("Answer", () => vm.answerPicked(e, picks.filter((c) => c.checked).map((c) => c.value)), true));
    }
    if (q.kind !== "confirm" && q.kind !== "multi") {
      const inp = el("input");
      inp.dataset.part = "inquiry-text";
      inp.type = "text";
      inp.placeholder = q.kind === "single" ? "Or answer in your own words" : "Your answer";
      inp.setAttribute("aria-label", "Your answer");
      controls.push(inp);
      const go = () => vm.answerTyped(e, inp.value);
      inp.onkeydown = (ev) => {
        if (ev.key === "Enter") go();
      };
      const free = el("div", "free");
      const gb = button("Answer", go);
      gb.dataset.part = "inquiry-answer";
      free.append(inp, gb);
      row.append(free);
    }
    const off = effect(() => {
      const state = e.state.value;
      st.textContent = e.status.value;
      controls.forEach((b) => {
        b.disabled = state === "sending";
      });
      if (state === "answered") {
        card.classList.add("answered");
        play(st, "m-show");
        card.dataset.state = "answered";
        qq.title = q.text;
        row.textContent = "";
      }
    });
    return { node: card, off: off };
  };
  // the rows a rewind set aside (#1355): one line; a press shows them under it, drawn as the transcript draws rows
  const asideNode = (e) => {
    const box = el("div", "aside"), line = el("button", "aside-line"), body = el("div", "aside-rows");
    box.dataset.part = "aside";
    line.dataset.part = "aside-line";
    body.dataset.part = "aside-rows";
    line.type = "button";
    line.onclick = () => vm.aside(e);
    box.append(line, body);
    let inner = [];
    const off = effect(() => {
      const open = e.open.value, list = e.inner.value || [];
      line.textContent = vm.st.asideText(e.n, open);
      line.setAttribute("aria-expanded", open ? "true" : "false");
      const pressed = body.hidden === open && dialog.contains(box);
      if (pressed && open) play(body, "m-open");
      body.hidden = !open;
      untracked(() => {
        if (inner.length !== list.length) {
          inner = list.map((x) => make(x));
          inner.forEach((n) => body.appendChild(n.node));
        }
        // the rows open under the line the reader pressed: it is no growth to follow to the end
        if (!pressed) return;
        held = dialog.scrollHeight;
        vm.stay(dialog.scrollTop, held, dialog.clientHeight);
      });
    });
    return {
      node: box,
      off: () => {
        off();
        inner.forEach((n) => {
          if (n.off) n.off();
        });
      },
    };
  };
  const make = (e) =>
    untracked(() =>
      e.kind === "msg" ? msgNode(e)
      : e.kind === "aside" ? asideNode(e)
      : e.kind === "think" ? thinkNode(e)
      : e.kind === "tools" ? toolsNode(e)
      : e.kind === "report" ? reportNode(e)
      : e.kind === "card" ? cardNode(e)
      : e.kind === "inquiry" ? inquiryNode(e)
      : { node: el("div", "notice" + (e.cls ? " " + e.cls : ""), e.text) },
    );
  const nodes = new Map();
  const drop = (n) => {
    if (n.off) n.off();
    n.node.remove();
  };

  const offs = [
    // THE TRANSCRIPT: entries in order after the earlier control; the live status row stays the last
    effect(() => {
      const list = vm.entries.value;
      untracked(() => {
        const want = new Set(list), gone = [];
        nodes.forEach((n, e) => {
          if (want.has(e)) return;
          gone.push(e);
          nodes.delete(e);
          drop(n);
        });
        const came = vm.still ? new Map() : arrivals(list, (e) => nodes.has(e), gone, vm.redrawn, vm.sent);
        let at = 1;
        list.forEach((e) => {
          let n = nodes.get(e);
          if (!n) {
            fresh = came.has(e);
            n = make(e);
            fresh = false;
            if (came.get(e)) n.node.classList.add(came.get(e));
            nodes.set(e, n);
          } else if (dialog.children[at] !== n.node) MOTIONS.forEach((c) => n.node.classList.remove(c));
          if (dialog.children[at] !== n.node) dialog.insertBefore(n.node, dialog.children[at] || null);
          at++;
        });
        if (dialog.children[dialog.children.length - 1] !== statusEl) dialog.appendChild(statusEl);
      });
    }),
    // THE HEAD, the composer's buttons, the live status row (#1250), the down control (#1242)
    effect(() => {
      const h = vm.head.value;
      const badge = $("badge"), pill = $("state"), cost = $("cost");
      if (badge.dataset.state !== h.state && h.glyph) play(badge, "m-pop");
      if (badge.dataset.state !== h.state) badge.style.setProperty("--sd", ringAt(vm.clock.now()));
      badge.dataset.state = h.state;
      badge.textContent = h.glyph;
      // at work the border of the robot's picture runs; at rest and done it has no sign
      badge.hidden = h.state === "idle" || h.state === "done";
      pill.dataset.state = h.state;
      pill.dataset.phase = h.phase;
      pill.dataset.reason = h.reason;
      pill.textContent = h.label;
      shown(pill, h.label !== "");
      $("setup").hidden = !h.setup;
      $("on").replaceChildren(
        ...h.about.map((a) => {
          const n = el("span", "", a.text);
          n.dataset.part = a.part;
          n.title = a.title;
          return n;
        }),
      );
      cost.textContent = h.cost;
      cost.hidden = h.cost === "";
      shown($("stop"), h.stop);
      shown($("sendnow"), h.sendNow);
      statusEl.textContent = h.status;
      shown(statusEl, h.status !== "");
      shown(down, h.down);
      // following, the view's place is its end (#1360): a browser that holds the rows on the screen in
      // theirs, as older ones leave the top, moves it off the end, and that reads as the reader's scroll
      dialog.style.overflowAnchor = h.down ? "" : "none";
    }),
    // THE LIVING ROBOT (#1481): it feels how the chat does, wakes when a person comes near, and says its mood in words
    (() => {
      const face = $("robot");
      let mood = "idle";
      const says = () => { face.title = (vm.name.peek() || "this chat") + ": " + MOODS[mood].label; face.setAttribute("aria-label", face.title); };
      const robot = mountRobot(face, { of: vm.id, skin: vm.skin.peek(), mood: vm.mood.peek(), told: (m) => { mood = face.dataset.mood = m; says(); } });
      const wake = () => robot.wake();
      const near = root.querySelector(".view") || root;
      ["pointerenter", "focusin"].forEach((k) => near.addEventListener(k, wake));
      const offs = [effect(() => robot.feel(vm.mood.value)), effect(() => robot.wear(face.dataset.skin = vm.skin.value)), effect(() => { vm.name.value; untracked(says); })];
      return () => {
        offs.forEach((off) => off());
        ["pointerenter", "focusin"].forEach((k) => near.removeEventListener(k, wake));
        robot.off();
      };
    })(),
    effect(() => {
      $("name").textContent = vm.name.value;
      text.placeholder = vm.placeholder.value;
    }),
    // WHAT THE CHAT'S OWN CALLS RUN (#1290): the head's count, and the list it opens
    effect(() => {
      const count = vm.runsCount.value, r = vm.runs.value, b = $("runs"), list = $("runslist");
      b.textContent = count;
      shown(b, count !== "");
      b.setAttribute("aria-expanded", String(r.open));
      shown(list, r.open && count !== "");
      list.replaceChildren(
        ...r.lines.map((t) => {
          const n = el("div", "runs-line", t);
          n.dataset.part = "jobs-line";
          return n;
        }),
      );
    }),
    // THE COMPOSER: the model's draft (a sent one empties it). The field is as high as its text by the
    // box around it, which holds the same text unseen (#1365): a field made one line high to be measured
    // gives the dialog above its room for that moment, and the conversation slips off its end
    effect(() => {
      const d = vm.draft.value;
      $("grow").dataset.text = d;
      if (text.value !== d) text.value = d;
    }),
    // MY QUEUED SENDS: one bubble each until its stored row is read
    (() => {
      const qnodes = new Map();
      return effect(() => {
        const qs = vm.queue.value;
        untracked(() => {
          qnodes.forEach((n, q) => {
            if (qs.includes(q)) return;
            qnodes.delete(q);
            n.remove();
          });
          qs.forEach((q, i) => {
            let n = qnodes.get(q);
            if (!n) {
              n = bubble("user", q.text, "");
              n.classList.add("queued");
              play(n, "m-sent");
              qnodes.set(q, n);
            }
            // one in its place stays there: put in again, it would enter again
            if (queue.children[i] !== n) queue.insertBefore(n, queue.children[i] || null);
          });
        });
      });
    })(),
    effect(() => {
      const e = vm.earlier.value, more = $("earlier");
      more.hidden = e.n <= 0;
      more.textContent = "Earlier: " + e.n + " message" + (e.n === 1 ? "" : "s");
      more.disabled = e.disabled;
    }),
    // scrolled up when the view went: the same place again; the down control: the end
    effect(() => {
      const t = vm.scrollTo.value;
      if (t && t.end === true) glide.toEnd();
      else if (t) dialog.scrollTop = t.top;
    }),
  ];

  // to question `e`: its card is brought into the dialog's view and its first control has the keyboard (the person
  // asked for it; a question that comes takes nothing). The dialog alone scrolls: a page may be drawn at a zoom
  const toAsk = (e) => {
    const n = e && nodes.get(e);
    if (!n) return false;
    glide.land();
    const a = n.node.getBoundingClientRect(), d = dialog.getBoundingClientRect(), z = d.height / dialog.offsetHeight || 1;
    dialog.scrollTop += (a.top - d.top) / z - Math.max(12, (d.height / z - a.height / z) / 2);
    const first = n.node.querySelector("button,input");
    if (first) first.focus({ preventScroll: true });
    return true;
  };
  offs.push(
    effect(() => {
      const n = vm.asks.value.length, b = $("asks");
      b.textContent = n === 1 ? "1 question for you" : n + " questions for you";
      shown(b, n > 0);
    }),
    // what a head over this view says of the agent (`ctx.page.head`), and how the page's next key steps through its questions
    effect(() => {
      const h = vm.head.value, asks = vm.asks.value;
      if (vm.page && typeof vm.page.head === "function") vm.page.head({ state: h.state === "idle" ? "" : h.state, label: h.label, chat: true, robot: vm.skin.value, mood: vm.mood.value, since: asks.length ? asks[0].q.ts : 0, next: () => toAsk(vm.nextAsk(false)) });
    }),
  );
  $("asks").onclick = () => toAsk(vm.nextAsk(true));
  down.onclick = () => vm.down();
  $("send").onclick = () => {
    vm.typed(text.value);
    vm.press();
  };
  $("sendnow").onclick = () => {
    vm.typed(text.value);
    vm.submit(true);
  };
  $("stop").onclick = () => vm.stop();
  $("runs").onclick = () => vm.toggleRuns();
  $("setup").onclick = () => vm.setup();
  $("clear").onclick = () => vm.clear();
  $("earlier").onclick = () => vm.more();
  text.addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter" || ev.shiftKey) return;
    ev.preventDefault();
    vm.typed(text.value);
    vm.submit();
  });
  text.addEventListener("input", () => vm.typed(text.value));
  const onKey = (ev) => {
    if (ev.key === "Escape" && vm.escape()) ev.preventDefault();
  };
  window.addEventListener("keydown", onKey);
  // FOLLOWING (#1242, #1289): the view goes to the end only when what it holds grew below (a row,
  // a streamed part, the live status row shown) while the reader follows; a head change alone moves nothing
  let held = dialog.scrollHeight;
  // a reader's scroll is judged against the height it sees, and that height is the one held: a
  // height that changed with no mutation (a late image, a font) is never read as growth later
  // A COPY gives a drawn message as it was written (#1353), not the signs' places on the screen.
  // The selection is read through the shadow root the frame is drawn in; with none of a drawn
  // message in it, the browser copies as it does
  const holds = (range, n) => {
    const r = document.createRange();
    r.selectNodeContents(n);
    if (r.comparePoint(range.startContainer, range.startOffset) >= 0) r.setStart(range.startContainer, range.startOffset);
    if (!r.collapsed && r.comparePoint(range.endContainer, range.endOffset) <= 0) r.setEnd(range.endContainer, range.endOffset);
    return r.toString();
  };
  const copied = () => {
    const sel = document.getSelection(), [at] = (sel && sel.getComposedRanges && sel.getComposedRanges({ shadowRoots: [root] })) || [];
    if (!at || !dialog.contains(at.startContainer) || !dialog.contains(at.endContainer)) return "";
    const range = document.createRange();
    range.setStart(at.startContainer, at.startOffset);
    range.setEnd(at.endContainer, at.endOffset);
    let drawn = false;
    const parts = [...dialog.children].filter((n) => range.intersectsNode(n)).map((n) => {
      const m = n.querySelector(".msg"), was = m && texts.get(m);
      if (!was) return holds(range, n.tagName === "DETAILS" && !n.open ? n.firstElementChild : n);
      const src = selectedSource(was.md, was.txt, range);
      if (src !== "") drawn = true;
      return src;
    });
    return drawn ? parts.filter((t) => t !== "").join("\n\n") : "";
  };
  dialog.addEventListener("copy", (e) => {
    const src = copied();
    if (src === "") return;
    e.clipboardData.setData("text/plain", src);
    e.preventDefault();
  });
  // A READER'S MOVE has a hand in it: a wheel, a finger, a pointer held on the bar, a key; it goes on while the view
  // coasts. A browser moves the view by itself too, right after the rows changed (Safari, when a bubble is taken out to be
  // put in again): that is never the reader's scroll up, and following, the view goes back to the end
  let until = 0, changed = 0;
  const byHand = (ms = 400) => (until = Math.max(until, Date.now() + ms)), hand = () => pressed || Date.now() < until;
  const letGo = () => (pressed = false);
  ["wheel", "touchmove", "keydown"].forEach((k) => dialog.addEventListener(k, () => {
    // the reader takes the view from where the glide was going
    glide.land();
    byHand();
  }, { passive: true }));
  dialog.addEventListener("pointerdown", () => {
    pressed = true;
    byHand();
  });
  ["pointerup", "pointercancel"].forEach((k) => window.addEventListener(k, letGo));
  dialog.addEventListener("pointermove", (e) => { if (e.buttons === 0) letGo(); });
  dialog.addEventListener("scroll", () => {
    held = dialog.scrollHeight;
    // the glide's own steps: the view is counted as at the end it goes to
    if (glide.scrolled()) return;
    if (hand()) byHand(200);
    else if (vm.following() && Date.now() - changed < 300) dialog.scrollTop = held;
    vm.scrolled(dialog.scrollTop, held, dialog.clientHeight);
  });
  // The view's own jump is recorded as where it is (`scrolled`), or a reader's small scroll up in the
  // same frame reads as no move against a stale place; a reader's move not yet heard is taken first,
  // against the height before the growth.
  const follower = new MutationObserver(() => {
    const h = dialog.scrollHeight, grew = h > held, before = held;
    held = h;
    changed = Date.now();
    if (!grew) return;
    if (hand()) vm.scrolled(dialog.scrollTop, before, dialog.clientHeight);
    if (!vm.following()) return;
    vm.scrolled(glide.toEnd(), dialog.scrollHeight, dialog.clientHeight);
  });
  follower.observe(dialog, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["hidden"] });
  // A box that changed size (the window, the frame, the composer) moves the end with no scroll of the
  // reader's: following, the view is at the new end before the browser tells of the move.
  const sized = new ResizeObserver(() => {
    held = dialog.scrollHeight;
    if (!vm.following()) return;
    vm.scrolled(glide.toEnd(true), held, dialog.clientHeight);
  });
  sized.observe(dialog);

  return () => {
    offs.forEach((off) => off());
    follower.disconnect();
    glide.stop();
    sized.disconnect();
    window.removeEventListener("keydown", onKey);
    ["pointerup", "pointercancel"].forEach((k) => window.removeEventListener(k, letGo));
    ["animationend", "animationcancel"].forEach((k) => root.removeEventListener(k, played));
    // the cards' renderers unmount with the frame
    nodes.forEach((n) => {
      if (n.off) n.off();
    });
    nodes.clear();
  };
}

/** THE CHAT'S SOFT MOVES in `dialog`: the way to its end, and the rows that changed place (one folded or opened, the
 *  status row that left). Both are steps of the same kind (`cmGlide`), at the screen's pace, and nothing runs once all
 *  is at its place. No glide: for a reader who asked for less motion, while the chat is first filled, in a hidden tab. */
function glider(dialog, st, held, hand) {
  const { cmGlide, cmGlideFrom, cmMoved } = st;
  const calm = typeof matchMedia === "function" ? matchMedia("(prefers-reduced-motion:reduce)") : { matches: false };
  const offs = new Map();
  let at = null, set = 0, last = 0, frame = null, filled = 0, tops = new Map(), top = 0, moved = 0;
  const end = () => dialog.scrollHeight - dialog.clientHeight;
  const still = () => calm.matches || typeof requestAnimationFrame !== "function" || document.hidden === true || !filled || Date.now() - filled < 600;
  const put = (y) => {
    dialog.scrollTop = y;
    set = top = dialog.scrollTop;
  };
  const run = () => {
    if (frame !== null) return;
    last = performance.now();
    frame = requestAnimationFrame(step);
  };
  const step = (now) => {
    frame = null;
    const ms = Math.min(64, now - last);
    last = now;
    // a pointer held down keeps what it is on under it
    if (!held()) {
      if (at !== null) {
        const e = end();
        at = e - cmGlide(e - at, ms);
        put(at);
        if (at >= e) at = null;
      }
      for (const [n, d] of offs) {
        const left = cmGlide(d, ms);
        n.style.translate = left === 0 ? "" : "0 " + left.toFixed(2) + "px";
        if (left === 0) offs.delete(n);
        else offs.set(n, left);
      }
    }
    if (at !== null || offs.size > 0) frame = requestAnimationFrame(step);
  };
  const land = () => {
    if (at === null) return;
    at = null;
    put(dialog.scrollHeight);
  };
  const look = () => {
    top = dialog.scrollTop;
    tops = new Map();
    for (const n of dialog.children) if (n.offsetHeight > 0) tops.set(n, n.offsetTop);
    if (!filled && dialog.scrollHeight > dialog.clientHeight) filled = Date.now();
  };
  // a row's move is the page's own: what the reader's scroll moved is none
  const rows = new MutationObserver(() => {
    const was = tops, before = top;
    look();
    if (still() || Date.now() - moved < 200) return;
    const h = dialog.clientHeight, all = dialog.scrollHeight;
    for (const [n, y] of tops) {
      if (!was.has(n) || y - top > h || y + n.offsetHeight < top) continue;
      const off = offs.get(n) || 0, d = cmMoved(off, was.get(n) - before, y - top, all - y - n.offsetHeight, h);
      if (d === off) continue;
      n.style.translate = d === 0 ? "" : "0 " + d.toFixed(2) + "px";
      if (d === 0) offs.delete(n);
      else offs.set(n, d);
    }
    if (offs.size > 0) run();
  });
  rows.observe(dialog, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["hidden", "open"] });
  return {
    /** To the end, `now` at once; where the view will stand. */
    toEnd(now) {
      const e = end(), from = at ?? dialog.scrollTop;
      // no glide against the reader: while a hand moves the view, the end is taken at once as it was before
      if ((now && at === null) || hand() || still() || e - from < 1) {
        at = null;
        put(dialog.scrollHeight);
        return dialog.scrollTop;
      }
      at = cmGlideFrom(from, e, dialog.clientHeight);
      run();
      return e;
    },
    land,
    /** A scroll was heard: whether it was the glide's own. */
    scrolled() {
      // what the browser itself moved on the way, the next step puts right
      if (at !== null && (!hand() || Math.abs(dialog.scrollTop - set) <= 1)) return true;
      at = null;
      if (Math.abs(dialog.scrollTop - set) > 1) moved = Date.now();
      top = dialog.scrollTop;
      return false;
    },
    stop() {
      rows.disconnect();
      if (frame !== null) cancelAnimationFrame(frame);
    },
  };
}

/** The chat's view in `ctx`, with chat_state's steps (`state`) and a clock: the VM and its view;
 *  returns the unmount (the model stays with the page). */
export function attach(ctx, services) {
  const style = document.createElement("style");
  style.textContent = (typeof ctx.page.skin === "string" ? ctx.page.skin + "\n" : "") + markdownCss() + STYLE;
  ctx.root.appendChild(style);
  ctx.body.innerHTML = MARKUP;
  const vm = new ChatVM({ agent: ctx.agent, id: ctx.id, page: ctx.page, state: services.state, clock: services.clock });
  const off = render(ctx.root, vm);
  return () => {
    off();
    vm.dispose();
    style.remove();
  };
}

// the page's clock
var CLOCK = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (t) => clearTimeout(t),
  setInterval: (fn, ms) => setInterval(fn, ms),
  clearInterval: (t) => clearInterval(t),
};

export function mount(ctx) {
  // chat_state.js is in front of this text (`chat_bundle.rs`): its steps are the VM's rules
  return attach(ctx, {
    state: { cmNew, cmQueue, cmReturned, cmAcked, cmSeen, cmDrawn, cmJoined, cmPhase, cmRetry, cmTold, cmCalling, cmLost, cmStatus, cmRuns, cmWaits, cmCuts, cmScrolled, cmStay, cmFollow, cmGlide, cmGlideFrom, cmMoved, cmDownShown, cmSendAction, passCost, runningCost, aboutParts, cmRan, cmJobRow, cmMonitorRows, runsText, runsLines, REWIND_TEXT, REWIND_ASK, REWIND_NONE, foldsOf, rewound, rewindFrom, rewindInside, rowSaid, asideText },
    clock: CLOCK,
  });
}
