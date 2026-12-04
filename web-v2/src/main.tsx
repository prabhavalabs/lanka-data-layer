import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { BrowserRouter } from 'react-router'
import { onEngineRevisionChange } from './api/engine-revision'
import { App } from './App'
import { initI18n } from './i18n'
import './index.css'

const queryClient = new QueryClient({
  defaultOptions: { queries: { staleTime: 5 * 60 * 1000, refetchOnWindowFocus: false, retry: 1 } },
})
// analysis ids include the engine's revision: results (and the layers drawn from them) of an earlier revision are dropped
onEngineRevisionChange(() => void queryClient.invalidateQueries({ predicate: (q) => q.queryKey.includes('analysis') }))

// the language (and its font) is loaded before the first render, so the page never flashes in English
void initI18n().then(() =>
  createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <BrowserRouter>
        <App />
      </BrowserRouter>
    </QueryClientProvider>
  </StrictMode>,
  ),
)
