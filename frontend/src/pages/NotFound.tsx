import { useNavigate } from 'react-router-dom'
import { motion } from 'motion/react'
import { FiArrowLeft } from 'react-icons/fi'
import { Button } from '../components/ui'

export default function NotFound() {
  const navigate = useNavigate()
  return (
    <motion.div
      initial={{ opacity: 0, y: 10 }}
      animate={{ opacity: 1, y: 0 }}
      className="min-h-[60vh] flex items-center justify-center p-6"
    >
      <div className="glass rounded-3xl p-12 text-center max-w-md">
        <div className="text-6xl font-black text-accent-500 mb-3">404</div>
        <div className="text-lg font-semibold text-white">Страница не найдена</div>
        <p className="text-sm text-ink-400 mt-1.5">Возможно, она была перемещена или удалена.</p>
        <Button variant="primary" className="mt-6" onClick={() => navigate('/')}>
          <FiArrowLeft size={17} /> На главную
        </Button>
      </div>
    </motion.div>
  )
}
