import { useToasts } from "../store/toast";

export function Toasts() {
  const toasts = useToasts((s) => s.toasts);
  return (
    <div className="pointer-events-none fixed right-4 bottom-4 z-50 flex flex-col gap-2">
      {toasts.map((t) => (
        <div key={t.id} className="pop-in max-w-[360px] rounded-lg border border-line bg-surface px-3 py-2 shadow-pop">
          {t.message}
        </div>
      ))}
    </div>
  );
}
