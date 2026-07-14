// Fixture: JSX elements, which the TSX grammar parses and the TypeScript
// grammar does not.

interface PanelProps {
  title: string;
  count: number;
}

export function Panel({ title, count }: PanelProps) {
  return (
    <div className="panel">
      <h2>{title}</h2>
      <span>{count}</span>
    </div>
  );
}

export function Empty() {
  return <div className="panel">{null}</div>;
}
