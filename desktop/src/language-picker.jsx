import { useMemo } from "react";
import { Combobox } from "@base-ui/react/combobox";
import { Check, ChevronDown, Languages, Search } from "lucide-react";
import { Button } from "../ui/Button";
import { language, languages, t } from "./i18n";
import { languageOptions, matchesLanguage } from "./i18n/language-options";

function Flag({ code }) {
  return <img className="language-flag" src={`flags/${code}.svg`} alt="" width="20" height="15" draggable={false} />;
}

export function LanguagePicker({ preference, system, disabled, onChange }) {
  const active = language();
  const items = useMemo(() => languageOptions(system), [active, system]);
  const selected = items.find(item => item.code === preference) ?? items[0];
  const label = preference ? languages[active] : t("System ({language})", { language: languages[active] });

  return (
    <div className="language-setting">
      <span id="language-label"><Languages size={16} aria-hidden="true" />{t("Language")}</span>
      <Combobox.Root
        items={items}
        value={selected}
        disabled={disabled}
        filter={matchesLanguage}
        autoHighlight
        itemToStringLabel={item => item.name}
        itemToStringValue={item => item.code}
        isItemEqualToValue={(a, b) => a.code === b.code}
        onValueChange={item => {
          if (item && item.code !== preference) onChange(item.code);
        }}
      >
        <Combobox.Trigger
          render={<Button type="button" variant="outline" />}
          aria-labelledby="language-label language-value"
        >
          <span id="language-value">{label}</span>
          <Flag code={selected.flag} />
          <ChevronDown data-slot="select-icon" aria-hidden="true" />
        </Combobox.Trigger>
        <Combobox.Portal>
          <Combobox.Positioner align="end" sideOffset={4} className="language-positioner">
            <Combobox.Popup className="language-popup dropdown-glass" data-slot="popover-popup" aria-labelledby="language-label">
              <div className="language-search">
                <Search size={15} aria-hidden="true" />
                <Combobox.Input
                  aria-label={t("Search languages")}
                  placeholder={t("Search languages")}
                  spellCheck={false}
                />
              </div>
              <Combobox.Empty className="language-empty">{t("No languages found.")}</Combobox.Empty>
              <Combobox.List className="language-list">
                {item => (
                  <Combobox.Item key={item.code} value={item} className="language-item">
                    <span lang={item.code || active}>{item.name}</span>
                    <Combobox.ItemIndicator><Check size={15} aria-hidden="true" /></Combobox.ItemIndicator>
                    <Flag code={item.flag} />
                  </Combobox.Item>
                )}
              </Combobox.List>
            </Combobox.Popup>
          </Combobox.Positioner>
        </Combobox.Portal>
      </Combobox.Root>
    </div>
  );
}
