import { Check } from "lucide-react";
import type { ReactNode } from "react";
import { Checkbox } from "react-aria-components";

interface Props {
  isDone: boolean;
  onChange(done: boolean): void;
  /** Its name, where no text beside the box says what it's for. */
  label?: string;
  className?: string;
  children?: ReactNode;
}

/** The box that marks a to-do done, in the list and in the to-do itself. */
export function DoneBox({ isDone, onChange, label, className = "", children }: Props) {
  return (
    <Checkbox className={`done-box ${className}`} aria-label={label} isSelected={isDone} onChange={onChange}>
      {({ isSelected }) => (
        <>
          <span className="box">{isSelected && <Check size={12} strokeWidth={3} aria-hidden />}</span>
          {children}
        </>
      )}
    </Checkbox>
  );
}
