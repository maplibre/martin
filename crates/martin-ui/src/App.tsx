import { ThemeProvider } from 'next-themes';
import { Header } from '@/components/header';
import { TooltipProvider } from '@/components/ui/tooltip';
import MartinTileserverDashboard from './Dashboard';

function App() {
  return (
    <div className="font-sans">
      <ThemeProvider attribute="class" defaultTheme="system" disableTransitionOnChange enableSystem>
        <TooltipProvider>
          <div className="bg-background min-h-screen">
            <Header />
            <MartinTileserverDashboard />
          </div>
        </TooltipProvider>
      </ThemeProvider>
    </div>
  );
}

export default App;
