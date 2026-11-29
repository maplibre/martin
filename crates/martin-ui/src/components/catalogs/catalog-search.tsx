import { Search, X } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { cn } from '@/lib/utils';

const TRAILING_ELLIPSIS = /\.\.\.$/;

interface CatalogSearchProps {
  placeholder: string;
  value: string;
  onChange: (query: string) => void;
  className?: string;
}

/** Search box that filters the open catalog, with a button to clear it. */
export function CatalogSearch({ placeholder, value, onChange, className }: CatalogSearchProps) {
  return (
    <div className={cn('relative w-full sm:w-72', className)}>
      <Search
        aria-hidden="true"
        className="text-muted-foreground pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2"
      />
      <Input
        aria-label={placeholder.replace(TRAILING_ELLIPSIS, '')}
        className="px-9 [&::-webkit-search-cancel-button]:appearance-none"
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        type="search"
        value={value}
      />
      {value ? (
        <Button
          aria-label="Clear search"
          className="absolute top-1/2 right-0.5 size-10 -translate-y-1/2 sm:size-9"
          onClick={() => onChange('')}
          size="icon"
          variant="ghost"
        >
          <X />
        </Button>
      ) : null}
    </div>
  );
}
