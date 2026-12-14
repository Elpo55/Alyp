import React, { useState } from "react";
import { t } from "./i18n";

export function NumberSetting({
  label,
  ariaLabel,
  className,
  value,
  onChange,
  min = 0,
  max,
  step = 1,
  minNonzero,
  validate,
  disabled,
}) {
  const [draft, setDraft] = useState(null);
  const invalid = Boolean(draft?.error && !draft.restored);
  const errorId = React.useId();
  const rangeError = minNonzero
    ? t("Enter 0 or a number from {min} to {max}.", { min: minNonzero, max })
    : max === undefined
      ? t("Enter a number of at least {min}.", { min })
      : t("Enter a number from {min} to {max}.", { min, max });

  return (
    <div className={className}>
      <label>
        {label}
        <input
          type="number"
          aria-label={ariaLabel}
          {...{ min, max, step, disabled }}
          value={draft?.text ?? value}
          aria-invalid={invalid || undefined}
          aria-describedby={draft?.error ? errorId : undefined}
          onChange={(event) => {
            const input = event.currentTarget;
            const number = input.valueAsNumber;
            let error;
            if (!Number.isFinite(number)) error = t("Enter a number.");
            else if (
              input.validity.rangeUnderflow ||
              input.validity.rangeOverflow ||
              (minNonzero && number !== 0 && number < minNonzero)
            )
              error = rangeError;
            else if (input.validity.stepMismatch)
              error =
                step === 1
                  ? t("Enter a whole number.")
                  : t("Use increments of {step}.", { step });
            else error = validate?.(number);
            const original = draft?.original ?? value;
            setDraft({ text: input.value, error, original, committed: error ? value : number });
            if (!error && number !== value) onChange(number);
          }}
          onBlur={() =>
            setDraft(invalid ? { error: draft.error, restored: true } : null)
          }
          onKeyDown={(event) => {
            if (event.key === "Escape" && draft) {
              event.preventDefault();
              event.stopPropagation();
              if (!draft.restored && value === draft.committed && draft.original !== value)
                onChange(draft.original);
              setDraft(null);
            }
            if (event.key === "Enter") {
              event.preventDefault();
              event.currentTarget.blur();
            }
          }}
        />
      </label>
      {draft?.error && (
        <p id={errorId} className="field-error" role="status">
          {draft.restored && t("Previous value kept.") + " "}
          {draft.error}
        </p>
      )}
    </div>
  );
}
