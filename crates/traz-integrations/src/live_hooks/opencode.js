// Tells traz what OpenCode is doing, so that you and other coding agents can see
// it (`traz agents`). `traz setup opencode` wrote this file and keeps it up to
// date. Remove it to stop that.
import { spawn } from "node:child_process";

const TRAZ = "__TRAZ__";

export const Traz = async ({ directory }) => {
  // The chats that work on a task, the latest last, and those of subagents.
  const busy = new Set();
  const subagents = new Set();

  // OpenCode does not wait for traz. Its calls run one after the other, because
  // they have to arrive in this order.
  let last = Promise.resolve();
  const tell = (event, session, more = {}) => {
    const input = JSON.stringify({ session_id: session, cwd: directory, ...more });
    last = last.then(
      () =>
        new Promise((done) => {
          try {
            const traz = spawn(TRAZ, ["hook", "opencode", event], {
              stdio: ["pipe", "ignore", "ignore"],
              windowsHide: true,
            });
            traz.on("error", done);
            traz.on("close", done);
            traz.stdin.on("error", () => {});
            traz.stdin.end(input);
          } catch {
            done();
          }
        }),
    );
  };
  const end = (event, session, more) => {
    if (busy.delete(session)) tell(event, session, more);
  };

  const handlers = {
    "session.created": ({ info }) => {
      if (info.parentID) subagents.add(info.id);
      else tell("SessionStart", info.id);
    },
    "session.updated": ({ info }) => {
      if (info.parentID) subagents.add(info.id);
    },
    "session.deleted": ({ info }) => {
      busy.delete(info.id);
      if (!subagents.delete(info.id)) tell("SessionEnd", info.id);
    },
    "session.idle": ({ sessionID }) => end("Stop", sessionID),
    "session.status": ({ sessionID, status }) => {
      if (status.type === "idle") end("Stop", sessionID);
    },
    "session.error": ({ sessionID, error }) => {
      if (error?.name === "MessageAbortedError") return end("Interrupt", sessionID);
      const message = error?.data?.message || error?.name;
      end("StopFailure", sessionID, { error: { message } });
    },
    "permission.asked": (asked) =>
      ask(asked.sessionID, [asked.permission, asked.patterns?.[0]].filter(Boolean).join(": ")),
    "permission.updated": (asked) => ask(asked.sessionID, asked.title || asked.type),
    "permission.replied": ({ sessionID }) => goOn(sessionID),
    "question.asked": (asked) => ask(asked.sessionID, asked.questions?.[0]?.question),
    "question.replied": ({ sessionID }) => goOn(sessionID),
    "question.rejected": ({ sessionID }) => goOn(sessionID),
    // It does not say which chat this was.
    "file.edited": ({ file }) => {
      const session = [...busy].at(-1);
      if (session) tell("afterFileEdit", session, { file_path: file });
    },
  };
  // A subagent asks the user in the name of the chat that started it, but does
  // not say which one that is.
  const mainChat = (session) => (subagents.has(session) ? [...busy].at(-1) : session);
  const ask = (session, message) => {
    const chat = mainChat(session);
    if (chat) tell("PermissionRequest", chat, { notification_type: "permission_prompt", message });
  };
  const goOn = (session) => {
    const chat = mainChat(session);
    if (chat) tell("PermissionReplied", chat);
  };

  return {
    "chat.message": async ({ sessionID }, { parts }) => {
      if (subagents.has(sessionID)) return;
      const own = parts.filter((part) => part.type === "text" && !part.synthetic);
      busy.delete(sessionID);
      busy.add(sessionID);
      tell("UserPromptSubmit", sessionID, { prompt: own.map((part) => part.text).join("\n") });
    },
    event: async ({ event }) => {
      try {
        handlers[event.type]?.(event.properties);
      } catch {
        // Another version of OpenCode says it in another way.
      }
    },
  };
};
