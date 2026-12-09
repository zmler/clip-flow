import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

// Tauri 使用固定端口，端口被占用时不要自动切换
export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/**']
    }
  }
})
