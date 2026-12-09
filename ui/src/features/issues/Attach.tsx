import { useRef } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/localeText";
import Button from "../../ui/Button";
import { type IssuePageProps as Props } from "./issuePageProps";

export function Attach({
  id,
  onWrite,
  onError,
  label = "Attach",
  size = "md",
  variant = "secondary",
}: {
  id: string;
  onWrite: Props["onWrite"];
  onError: Props["onError"];
  label?: string;
  size?: "sm" | "md";
  variant?: "primary" | "secondary" | "ghost";
}) {
  const t = useTranslate();
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <Button size={size} variant={variant} onClick={() => input.current?.click()}>
        {t(label)}
      </Button>
      <input
        ref={input}
        type="file"
        multiple
        className="hidden"
        onChange={(e) => {
          const list = e.target.files;
          if (!list) return;
          for (const f of Array.from(list)) {
            api
              .attach(id, f.name, f)
              .then((r) => onWrite(r, `${id} attach ${f.name}`))
              .catch((err) => onError(err, `attach ${f.name}`));
          }
          e.target.value = "";
        }}
      />
    </>
  );
}
