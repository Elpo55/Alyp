import { Dialog as Primitive } from "@base-ui/react/dialog";
import { XIcon } from "lucide-react";
import type { ReactNode, RefObject } from "react";
import { Button } from "./Button";
import { t } from "../src/i18n";
import { DIALOG_BACKDROP_CLASS, DIALOG_POPUP_CLASS } from "./dialog-styles";

export function Dialog({
  title,
  children,
  onClose,
  initialFocus,
  finalFocus,
  className = "file-dialog",
}: {
  title: string;
  children: ReactNode;
  onClose: () => void;
  finalFocus?: RefObject<HTMLElement | null>;
  initialFocus?: RefObject<HTMLElement | null>;
  className?: string;
}) {
  return (
    <Primitive.Root
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <Primitive.Portal>
        <Primitive.Backdrop className={DIALOG_BACKDROP_CLASS} data-slot="dialog-backdrop" />
        <Primitive.Viewport className="fixed inset-0 z-50 grid place-items-center p-6 [-webkit-app-region:no-drag]">
          <Primitive.Popup
            className={
              DIALOG_POPUP_CLASS + " text-popover-foreground " + className
            }
            data-slot="dialog-popup"
            initialFocus={initialFocus}
            finalFocus={finalFocus}
          >
            <div className="file-heading">
              <Primitive.Title className="text-xl font-semibold">
                {title}
              </Primitive.Title>
              <Primitive.Close
                aria-label={t("Close dialog")}
                render={<Button variant="ghost" size="icon" />}
              >
                <XIcon />
              </Primitive.Close>
            </div>
            {children}
          </Primitive.Popup>
        </Primitive.Viewport>
      </Primitive.Portal>
    </Primitive.Root>
  );
}
