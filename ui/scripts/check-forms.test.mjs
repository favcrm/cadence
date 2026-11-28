import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { formsMissingNoValidate } from "./check-forms.mjs";

describe("formsMissingNoValidate", () => {
  it("allows single-line and multi-line forms with noValidate and JSX props", () => {
    const out = formsMissingNoValidate([
      {
        path: "ok.tsx",
        content: [
          "<form noValidate onSubmit={(e) => { e.preventDefault(); }}>",
          "</form>",
          "<form",
          '  className="grid gap-2"',
          "  onSubmit={(e) => { if (a > b) submit(e); }}",
          "  noValidate",
          ">",
          "</form>",
        ].join("\n"),
      },
    ]);
    assert.deepEqual(out, []);
  });

  it("ignores <form> inside comments", () => {
    const out = formsMissingNoValidate([
      {
        path: "DrawerShell.tsx",
        content: "/** `id` of the `<form>` in `body`. */\n// <form>\nexport const ok = true;\n",
      },
    ]);
    assert.deepEqual(out, []);
  });

  it("reports file and line number for forms lacking noValidate", () => {
    const out = formsMissingNoValidate([
      {
        path: "Bad.tsx",
        content: "export function Bad() {\n  return (\n    <form className=\"x\" onSubmit={() => {}}>\n    </form>\n  );\n}\n",
      },
    ]);
    assert.deepEqual(out, [{ path: "Bad.tsx", line: 3 }]);
  });

  it("rejects noValidate={false} and does not let JSX apostrophes bleed into comments", () => {
    const out = formsMissingNoValidate([
      {
        path: "ExplicitFalse.tsx",
        content: "<form noValidate={false}>\n</form>\n",
      },
      {
        path: "Apostrophe.tsx",
        content: "export function A() {\n  return <p>Don't panic</p>;\n}\n// <form>\n",
      },
    ]);
    assert.deepEqual(out, [{ path: "ExplicitFalse.tsx", line: 1 }]);
  });
});
