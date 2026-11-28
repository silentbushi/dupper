export function Placeholder({ title, phase, text }: { title: string; phase: number; text: string }) {
  return (
    <div className="flex max-w-[1240px] flex-col gap-6 px-9 pt-7 pb-10">
      <h1 className="text-[22px] font-semibold tracking-tight">{title}</h1>
      <div className="card flex flex-col items-start gap-2 p-6">
        <span className="chip">Fase {phase}</span>
        <p className="max-w-xl text-muted">{text}</p>
      </div>
    </div>
  );
}
