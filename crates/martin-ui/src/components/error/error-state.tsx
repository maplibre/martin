'use client';

import { AlertTriangle, RefreshCw, WifiOff } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';

export interface ErrorStateProps {
  title?: string;
  description?: string;
  error?: Error | string;
  onRetry?: () => void;
  isRetrying?: boolean;
  variant?: 'network' | 'server' | 'generic' | 'timeout';
  showDetails?: boolean;
}

export function ErrorState({
  title,
  description,
  error,
  onRetry,
  isRetrying = false,
  variant = 'generic',
  showDetails = false,
}: ErrorStateProps) {
  const getErrorConfig = () => {
    switch (variant) {
      case 'network':
        return {
          defaultDescription:
            'Unable to connect to the server. Please check your internet connection.',
          defaultTitle: 'Network Error',
          icon: <WifiOff className="text-destructive-foreground size-8" />,
        };
      case 'server':
        return {
          defaultDescription: 'The server encountered an error. Please try again later.',
          defaultTitle: 'Server Error',
          icon: <AlertTriangle className="text-destructive-foreground size-8" />,
        };
      case 'timeout':
        return {
          defaultDescription: 'The request took too long to complete. Please try again.',
          defaultTitle: 'Request Timeout',
          icon: <AlertTriangle className="size-8 text-orange-500" />,
        };
      default:
        return {
          defaultDescription: 'An unexpected error occurred. Please try again.',
          defaultTitle: 'Something went wrong',
          icon: <AlertTriangle className="text-destructive-foreground size-8" />,
        };
    }
  };

  const config = getErrorConfig();
  const errorMessage = typeof error === 'string' ? error : error?.message;

  return (
    <Card className="mx-auto w-full max-w-md">
      <CardHeader className="text-center">
        <div className="mb-4 flex justify-center">{config.icon}</div>
        <CardTitle className="text-lg">{title || config.defaultTitle}</CardTitle>
        <CardDescription>{description || config.defaultDescription}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        {showDetails && errorMessage ? (
          <div className="bg-destructive rounded-md border border-red-200 p-3">
            <p className="text-destructive-foreground font-mono text-sm wrap-break-word">
              {errorMessage}
            </p>
          </div>
        ) : null}
        {onRetry ? (
          <Button className="w-full" disabled={isRetrying} onClick={onRetry}>
            <RefreshCw className={`mr-2 size-4 ${isRetrying ? 'animate-spin' : ''}`} />
            {isRetrying ? 'Retrying...' : 'Try Again'}
          </Button>
        ) : null}
      </CardContent>
    </Card>
  );
}

export function InlineErrorState({
  message,
  onRetry,
  isRetrying = false,
  variant = 'generic',
}: {
  message: string;
  onRetry?: () => void;
  isRetrying?: boolean;
  variant?: 'network' | 'server' | 'generic';
}) {
  const getIcon = () => {
    switch (variant) {
      case 'network':
        return <WifiOff className="text-destructive-foreground size-4" />;
      case 'server':
        return <AlertTriangle className="text-destructive-foreground size-4" />;
      default:
        return <AlertTriangle className="text-destructive-foreground size-4" />;
    }
  };

  return (
    <div className="bg-destructive flex items-center justify-between rounded-md border border-red-200 p-3">
      <div className="flex items-center space-x-2">
        {getIcon()}
        <span className="destructive-foreground text-sm">{message}</span>
      </div>
      {onRetry ? (
        <Button
          className="gap-1"
          disabled={isRetrying}
          onClick={onRetry}
          size="sm"
          variant="outline"
        >
          <RefreshCw className={`size-4 ${isRetrying ? 'animate-spin' : ''}`} />
          {isRetrying ? 'Retrying' : 'Retry'}
        </Button>
      ) : null}
    </div>
  );
}
