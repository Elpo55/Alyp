import { useRef } from "react";
import { Search, X } from "lucide-react";
import { IconButton } from "./IconButton";
import { t } from "../src/i18n";

export function SearchField({ label, placeholder = label, inputRef, className = "", value, onChange, ...props }) {
  const field = useRef(null);
  const target = inputRef ?? field;
  return (
    <div className={("search-field " + className).trim()}>
      <Search size={15} aria-hidden="true" />
      <input
        ref={target}
        type="search"
        aria-label={label}
        placeholder={placeholder}
        value={value}
        onChange={event => onChange(event.target.value)}
        {...props}
      />
      {value && (
        <IconButton
          icon={X}
          label={t("Clear search")}
          onClick={() => {
            onChange("");
            target.current?.focus();
          }}
        />
      )}
    </div>
  );
}
