/* eslint-disable react-refresh/only-export-components */
import { Slot } from '@radix-ui/react-slot';
import { cva, type VariantProps } from 'class-variance-authority';
import type * as React from 'react';

import { cn } from '@/lib/utils';

const buttonVariants = cva(
  "disabled:bg-muted disabled:text-muted-foreground disabled:ring-border aria-invalid:border-destructive inline-flex shrink-0 cursor-pointer items-center justify-center gap-2 rounded-md text-sm font-medium whitespace-nowrap transition-colors disabled:pointer-events-none disabled:cursor-not-allowed disabled:shadow-none disabled:ring-1 disabled:ring-inset [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    defaultVariants: {
      size: 'default',
      variant: 'default',
    },
    variants: {
      size: {
        default: 'h-11 px-4 py-2 has-[>svg]:px-3.5 sm:h-9',
        icon: 'size-11 sm:size-9',
        lg: 'h-12 rounded-md px-6 has-[>svg]:px-4 sm:h-10',
        'lg-icon': 'size-11 sm:size-10',
        sm: 'h-11 gap-1.5 rounded-md px-3 has-[>svg]:px-2.5 sm:h-8',
      },
      variant: {
        default: 'bg-primary text-primary-foreground hover:bg-primary-hover shadow-xs',
        destructive: 'bg-destructive text-destructive-foreground shadow-xs hover:opacity-90',
        ghost: 'text-foreground hover:bg-accent hover:text-accent-foreground',
        link: 'text-brand underline-offset-4 hover:underline',
        outline:
          'border-input bg-card text-foreground hover:bg-accent hover:text-accent-foreground border shadow-xs',
        secondary: 'bg-secondary text-secondary-foreground hover:bg-accent',
      },
    },
  },
);
export type ButtonProps = React.ComponentProps<'button'> &
  VariantProps<typeof buttonVariants> & { asChild?: boolean };
function Button({ className, variant, size, asChild = false, ...props }: ButtonProps) {
  const Comp = asChild ? Slot : 'button';

  return (
    <Comp
      className={cn(buttonVariants({ className, size, variant }))}
      data-slot="button"
      {...props}
    />
  );
}

export { Button, buttonVariants };
