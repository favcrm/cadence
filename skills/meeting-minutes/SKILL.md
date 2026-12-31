---
name: meeting-minutes
description: Stage in-thread meeting recording cards, consolidate live transcripts into timestamp-cited Meeting Minutes drafts, and propose follow-up tickets. Use when a user asks to record a meeting, transcribe a call, take meeting notes, or turn a transcript into minutes.
---

# Meeting Minutes & Live Capture

Use this workflow when the user asks to record a meeting, transcribe a call, take live meeting notes, upload a meeting audio file, or turn a transcript into structured Meeting Minutes.

## 1. Starting meeting capture (Meeting Minutes app)

- The `meeting_capture` core tool has been retired. Do **not** attempt to call `meeting_capture`.
- Instead, direct the user to open the installed **`meeting-minutes`** workspace app (or use an existing **Meeting Minutes** card already in the thread) to:
  - record live audio with the microphone,
  - upload an existing audio recording, or
  - paste a transcript directly.
- When recommending a language setting in the app, suggest the most appropriate hint when known:
  - `zh-HK` or `yue` for Cantonese / Hong Kong bilingual meetings
  - `zh-CN` for Mandarin
  - `en` for English
- The user controls the microphone and audio upload directly from the Meeting Minutes app or card, and live transcription streams into Canvas.

## 2. Consent & honesty rules (strict)

- **Never claim recording has started** when directing the user to the **Meeting Minutes** app or card. Tell the user in one clear line that they can open **Meeting Minutes** (or use the card) and press **Start recording**, upload an audio file, or paste a transcript.
- **Never fabricate or guess** audio URLs, transcript quotes, speakers, timestamps, owners, or due dates.
- **Never claim raw audio was saved or stored** unless another tool explicitly stored an artifact/attachment. Only transcript segments returned by the host audio broker exist.
- If some chunks failed to transcribe (`[untranscribed ...]` notes or failed markers), call that out explicitly rather than papering over the gap.

## 3. Drafting `Meeting Minutes v1` (`artifact_put`)

When the user submits a transcript from the **Meeting Minutes** card (`Stop & draft` / `Draft minutes`), or asks to summarize a transcript:

1. Produce a Markdown document (`kind: "md"`, title e.g. `Meeting Minutes · <Title>` or `<Title> — Minutes`) via `artifact_put`.
2. Use this clean structure:
   - **Header metadata**: Title, `Session: <session_id>` (whenever a `mc_...` session id appears in the submitted transcript), Date/Time, Language, Duration, Participants (only if named; otherwise list in `To Confirm`).
   - **## Executive Summary**: 2–4 concise bullets covering the core outcome.
   - **## Key Decisions** (or **## 決議** in `zh-HK`): bullet list of settled decisions, each cited with `[MM:SS]`.
   - **## Action Items** (or **## 行動項目** in `zh-HK`): Markdown table with columns `| Owner | Action | Due | Citation |`. Every row must carry `[MM:SS]` (for example `[01:24]`).
   - **## Discussion Notes**: concise thematic bullets grounded in the transcript, with `[MM:SS]` citations.
   - **## To Confirm**: every uncertain point — missing owners (`Unassigned — to confirm`), ambiguous deadlines, inaudible passages, untranscribed chunks, or figures needing verification.
3. **Timestamp citations (`[MM:SS]`) & automatic Transcript marker sync**: Preserve exact `[MM:SS]` markers from the transcript on decisions, actions, and key discussion points. Citations placed under **Key Decisions** / **決議** and **Action Items** / **行動項目** automatically sync `Decision` and `Action` badges and filter chips onto the Transcript Canvas (and update on `v2` revisions), while Canvas Split View enables one-click jump-to-transcript.
4. **Bilingual Cantonese / Hong Kong English cleanup**:
   - Strip conversational filler particles (e.g. 「咁」「即係」「um」「uh」) while keeping domain nouns, mixed English technical/product terms, and figures faithful.
   - Write the minutes in clean **written Chinese (`zh-HK`)** when the meeting is predominantly Cantonese/Chinese unless the user explicitly asks for English; write in English when the meeting is English.
5. **Reply concisely in chat**:
   - Summarize in 1–2 lines: confirmation that `Meeting Minutes v1` is ready in Canvas, counts of Key Decisions / Action Items / `To Confirm` items, and an offer to stage follow-up tickets if wanted.
   - Do **not** paste the entire minutes document into the chat bubble.

## 4. Follow-up tickets (`propose_ticket`)

- Only call `propose_ticket` when the user asks to create tickets or confirms proposed action items.
- Each proposal should reference the exact decision/action and `[MM:SS]` timestamp context.
- Never claim a ticket was created — `propose_ticket` only stages a confirmation card for the user.
