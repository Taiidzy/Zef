import { Suspense, lazy } from 'react'
import { BrowserRouter, Routes, Route, Navigate, Outlet } from 'react-router-dom'
import { AuthProvider, useAuth } from './features/auth/AuthContext'
import { CenterLoader } from './components/ui'
import RootLayout from './layouts/RootLayout'
import Login from './features/auth/Login'
import Setup from './features/auth/Setup'

const Home = lazy(() => import('./pages/Home'))
const Films = lazy(() => import('./pages/Films'))
const FilmDetail = lazy(() => import('./pages/FilmDetail'))
const Serials = lazy(() => import('./pages/Serials'))
const SeriesDetail = lazy(() => import('./pages/SeriesDetail'))
const Watch = lazy(() => import('./pages/Watch'))
const Downloads = lazy(() => import('./pages/Downloads'))
const Settings = lazy(() => import('./pages/Settings'))
const ContinueWatching = lazy(() => import('./pages/ContinueWatching'))
const Search = lazy(() => import('./pages/Search'))
const Tasks = lazy(() => import('./pages/Tasks'))
const NotFound = lazy(() => import('./pages/NotFound'))

function RequireAuth() {
  const { user, loading } = useAuth()
  if (loading) return <CenterLoader />
  if (!user) return <Navigate to="/login" replace />
  return <Outlet />
}

export default function App() {
  return (
    <AuthProvider>
      <BrowserRouter>
        <Suspense fallback={<CenterLoader />}>
          <Routes>
            <Route path="/login" element={<Login />} />
            <Route path="/setup" element={<Setup />} />

            <Route element={<RequireAuth />}>
              <Route path="/watch/:type/:id" element={<Watch />} />

              <Route element={<RootLayout />}>
                <Route path="/" element={<Home />} />
                <Route path="/films" element={<Films />} />
                <Route path="/films/:id" element={<FilmDetail />} />
                <Route path="/serials" element={<Serials />} />
                <Route path="/serials/:id" element={<SeriesDetail />} />
                <Route path="/downloads" element={<Downloads />} />
                <Route path="/tasks" element={<Tasks />} />
                <Route path="/settings" element={<Settings />} />
                <Route path="/continue" element={<ContinueWatching />} />
                <Route path="/search" element={<Search />} />
                <Route path="*" element={<NotFound />} />
              </Route>
            </Route>
          </Routes>
        </Suspense>
      </BrowserRouter>
    </AuthProvider>
  )
}
