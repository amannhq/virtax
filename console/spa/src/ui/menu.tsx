import { Fragment, useLayoutEffect, useRef, useState, type ComponentProps } from "react";
import { Ellipsis, Loader2 } from "lucide-react";
import { Button as ShadcnButton } from "@/ui/shadcn/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/ui/shadcn/dropdown-menu";
import { act, type Action } from "./action";
import { Hint } from "./button";

const face =
  "size-small rounded-m border border-transparent text-muted shadow-none transition-colors duration-quick ease-settle hover:bg-hover hover:text-text focus-visible:ring-[3px] focus-visible:ring-focus active:brightness-90 data-[state=open]:bg-hover data-[state=open]:text-text dark:hover:bg-hover";

const item =
  "cursor-pointer rounded-m px-m py-s text-body! text-text focus:bg-hover focus:text-text data-[off]:cursor-not-allowed data-[off]:text-faint data-[off]:focus:text-faint data-[variant=destructive]:text-danger data-[variant=destructive]:focus:bg-danger-soft data-[variant=destructive]:focus:text-danger dark:data-[variant=destructive]:focus:bg-danger-soft data-[off]:data-[variant=destructive]:text-faint";

export function ActionMenu({ actions, label = "More", side = "bottom" }: { actions: (Action | "line")[]; label?: string; side?: "top" | "bottom" }) {
  const [armed, setArmed] = useState(false);
  const [open, setOpen] = useState(false);
  const [working, setWorking] = useState(false);
  const focusing = useRef(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const chosen = useRef(false);

  useLayoutEffect(() => {
    if (!armed || !focusing.current) return;
    focusing.current = false;
    trigger.current?.focus();
  }, [armed]);

  const choose = (action: Action) => {
    chosen.current = true;
    window.setTimeout(async () => {
      setWorking(true);
      try {
        await act(action);
      } finally {
        setWorking(false);
      }
    }, 0);
  };

  const button = (more: ComponentProps<typeof ShadcnButton>) => (
    <ShadcnButton ref={trigger} type="button" variant="ghost" size="icon-sm" aria-label={label} aria-busy={working || undefined} className={face} {...more}>
      {working ? <Loader2 className="size-3 animate-spin" aria-hidden /> : <Ellipsis className="size-4" aria-hidden />}
    </ShadcnButton>
  );

  if (!armed) {
    return button({
      "aria-haspopup": "menu",
      "aria-expanded": false,
      onPointerEnter: () => setArmed(true),
      onFocus: () => {
        focusing.current = true;
        setArmed(true);
      },
      onPointerDown: (event) => {
        if (event.button !== 0 || event.ctrlKey) return;
        event.preventDefault();
        setArmed(true);
        setOpen(true);
      },
    });
  }

  return (
    <DropdownMenu open={open} onOpenChange={setOpen} modal={false}>
      <Hint ready says={open ? undefined : label}>
        <DropdownMenuTrigger asChild>{button({})}</DropdownMenuTrigger>
      </Hint>
      <DropdownMenuContent
        align="end"
        side={side}
        sideOffset={4}
        onCloseAutoFocus={(event) => {
          if (!chosen.current) return;
          chosen.current = false;
          const now = document.activeElement;
          if (now !== null && now !== document.body && !trigger.current?.contains(now)) event.preventDefault();
        }}
        className="z-menu! min-w-[180px] rounded-l border border-raised-border bg-raised p-xs text-text shadow-menu duration-160 ease-settle"
      >
        {actions.map((action, index) =>
          action === "line" ? (
            <DropdownMenuSeparator key={index} className="mx-[-4px] my-xs bg-line" />
          ) : (
            <Fragment key={index}>
              <Hint says={action.off}>
                <DropdownMenuItem
                  textValue={action.label}
                  aria-disabled={action.off !== undefined || undefined}
                  data-off={action.off !== undefined || undefined}
                  variant={action.emphasis === "danger" ? "destructive" : "default"}
                  onSelect={(event) => {
                    if (action.off !== undefined) {
                      event.preventDefault();
                      return;
                    }
                    choose(action);
                  }}
                  className={item}
                >
                  {action.label}
                </DropdownMenuItem>
              </Hint>
            </Fragment>
          ),
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
