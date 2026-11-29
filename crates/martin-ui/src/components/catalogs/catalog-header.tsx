interface CatalogHeaderProps {
  /** What one entry is called, singular then plural, such as `['tile source', 'tile sources']`. */
  noun: readonly [string, string];
  searchQuery: string;
  /** Number of entries after filtering. */
  count: number;
  /** Number of entries before filtering. */
  total: number;
}

/** States how many entries the catalog holds, or how many match the search. */
export function CatalogHeader({ noun, searchQuery, count, total }: CatalogHeaderProps) {
  const filtered = searchQuery !== '' && count !== total;
  return (
    <h2 className="text-foreground text-lg font-semibold tabular-nums">
      {filtered ? (
        <>
          {count} <span className="text-muted-foreground font-normal">of {total}</span>
        </>
      ) : (
        total
      )}{' '}
      {(filtered ? total : count) === 1 ? noun[0] : noun[1]}
    </h2>
  );
}
