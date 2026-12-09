import { useTranslate } from "../../lib/locale";
import { parseQuickChoices, type QuickChoiceOption } from "./midRunSteering";

export default function QuickChoiceChips({
  choices,
  busy = false,
  onPick,
  titlePrefix = "answer",
}: {
  choices: readonly (string | (Omit<QuickChoiceOption, "value"> & { value?: string }))[];
  busy?: boolean;
  onPick: (value: string) => void;
  titlePrefix?: string;
}) {
  const t = useTranslate();
  const normalized = parseQuickChoices(choices);
  if (normalized.length === 0) return null;

  return (
    <div
      className="flex flex-wrap gap-2"
      role="group"
      aria-label={t("Quick choices")}
      data-quick-choices=""
    >
      {normalized.map((option) => (
        <button
          key={option.value}
          type="button"
          className="btn quick-choice-chip min-h-[44px] px-3.5 py-2 text-left"
          disabled={busy}
          title={`${t(titlePrefix)}: ${option.value}`}
          onClick={() => onPick(option.value)}
        >
          <span className="font-medium text-ink-100">{option.label}</span>
          {option.description && (
            <span className="block text-micro text-ink-400">{option.description}</span>
          )}
        </button>
      ))}
    </div>
  );
}
