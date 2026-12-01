import { FlaskConical } from "lucide-react";

export function Preview() {
  return (
    <div className="grid flex-1 place-items-center bg-bg">
      <div className="flex flex-col items-center gap-2 text-center">
        <div className="grid size-10 place-items-center rounded-lg border border-line bg-surface text-subtle shadow-pop">
          <FlaskConical size={18} />
        </div>
        <p className="font-medium">Preview</p>
        <p className="max-w-[280px] text-muted">
          Test runs of this workflow will show here: inputs, live progress and outputs.
        </p>
      </div>
    </div>
  );
}
