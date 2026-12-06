import { useState, type ComponentProps, type ReactNode } from "react";
import type { ModelOption } from "../../home/master";
import Composer, { type ComposerProps } from "./Composer";
import ComposerModelControls from "./ComposerModelControls";

export type AssistantModelPickerProps = ComponentProps<typeof ComposerModelControls>;

export interface AssistantComposerProps
  extends Omit<
    ComposerProps,
    "modelControls" | "textAssist" | "activeModelSupportsImages" | "onRequestSwitchModel"
  > {
  /** Capability-driven model and thinking-effort picker configuration. */
  modelPicker?: AssistantModelPickerProps | null;
  /** Optional custom node override when callers construct model controls themselves. */
  modelControls?: ReactNode;
}

/**
 * CAD-2811: Unified capability-driven AI assistant composer shared across
 * Owner Home, Member Home, and App Chat. Renders one consistent composer frame,
 * attachment workflow, model picker, and thinking-effort pill driven by props
 * and server capabilities rather than role-specific branching.
 */
export default function AssistantComposer({
  modelPicker,
  modelControls,
  ...composerProps
}: AssistantComposerProps) {
  const [activeModel, setActiveModel] = useState<ModelOption | null>(null);
  const [openPickerNonce, setOpenPickerNonce] = useState(0);

  return (
    <Composer
      {...composerProps}
      textAssist
      activeModelSupportsImages={modelPicker ? (activeModel?.supportsImages ?? null) : null}
      onRequestSwitchModel={
        modelPicker && modelPicker.canPickModel !== false
          ? () => setOpenPickerNonce((n) => n + 1)
          : undefined
      }
      modelControls={
        modelPicker ? (
          <ComposerModelControls
            {...modelPicker}
            openRequest={openPickerNonce}
            onActiveModelChange={(model) => {
              setActiveModel(model);
              modelPicker.onActiveModelChange?.(model);
            }}
          />
        ) : (
          modelControls
        )
      }
    />
  );
}
