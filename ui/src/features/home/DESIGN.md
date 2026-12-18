# Home chat cards

A card should answer three questions at a glance: what happened, what matters
now, and what can I do next? Keep the conversation readable when several cards
arrive together. Don't repeat the assistant answer or add a settings tutorial.

## Start with the closest working example

- [ReminderCard](ReminderCard.tsx): a receipt. Keep status and small reversible
  actions close to the subject. Replace the contents in place while editing;
  show only actions the current user can take in the current state.
- [RecordCard](RecordCard.tsx): a list. Align a short title with trailing
  metadata and put the reason or next step on the second line. Separate rows
  with a quiet rule, not another card. Make the row itself the control.
- [IssueCard](IssueCard.tsx): a reference. Reuse the board's issue navigation
  rather than constructing a second ticket viewer.
- [MorningBriefCard](MorningBriefCard.tsx): a summary. Lead with the useful
  change, show three priority tickets, then expand the rest in place. Don't
  describe a notification as a failure just because it stopped running.

## Frame and density

Use [TurnCard](../../ui/TurnCard.tsx), not a custom panel. Use `shape="button"`
for one destination without nested controls. For multiple actions use the
labelled region with `className="card chatcard"` and
`bodyClassName="chatcard-body"`. Pass the host's `density` through. The
[board styles](../../styles.css) own the width, inset, gaps, corner radius and
spacing after an answer. Don't copy those values into a feature stylesheet.

- Use the shared `icon` and `kindLabel` for identity. Keep the subject short,
  put factual state in `status` and use `headerAction` for a trailing control.
  Don't use a badge to repeat the title. Convey status in text, not colour alone.
- Use `turncard-title` for the main subject, secondary text for the supporting
  detail and micro text for time or references. Use the [theme tokens](../../../screen-ui/src/theme.css)
  and [screen UI guidance](../../../screen-ui/DESIGN.md) for both themes.
- Keep compact actions inline when they fit. Use `footer` only for a distinct
  action group. Omit it when empty. Prefer a single primary action, allow
  wrapping and keep destructive actions clearly labelled.
- A narrow card needs the same decision information as a wide one. Wrap long
  titles, dates and translated actions. Drop decorative cues before hiding
  useful content. Don't shrink text or fix the card height to fit.

## Morning Brief rollout

Keep the [Morning Brief v1 fixture](../../../tests/fixtures/chat-cards/morning-brief.json)
identical to `agenticos-v2/packages/contracts/fixtures/chat-cards/morning-brief.json`.
Release the agenticos-v2 API first. Verify that Home history includes both
the readable text and the optional `payload.morning_brief` for the recipient.
Then release the Cadence UI. Older clients still show the text; if the API is
rolled back or a historical entry has no card data, keep it text-only.

## Before review

Check the real Home thread at desktop and narrow phone widths in dark and light
mode. Include a long title, a translated label, an adjacent answer and another
card. Check wrapping, contrast, keyboard focus, touch targets, expansion and the
actual destination. Exercise applicable pending, failed, read-only and settled
states, then reload. Old or missing payloads must stay readable without offering
an action the server did not supply. Use synthetic data in shared previews.
