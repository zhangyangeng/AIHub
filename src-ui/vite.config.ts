import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'
import { fileURLToPath, URL } from 'node:url'

// Aihub 外壳 webview 前端构建配置。
// 关键点：
// 1. base './' —— 外壳通过 WebviewUrl::App("index.html") 从打包目录读静态文件，
//    资源必须是相对路径，否则 file:// 环境下加载不到。
// 2. dev server 固定端口 + strictPort，避免和 Tauri 抢端口。
export default defineConfig({
  plugins: [vue()],
  base: './',
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  clearScreen: false,
  server: {
    // 这个端口要和 tauri.conf.json 的 build.devUrl、index.html 的 CSP（HMR 的
    // ws:// 地址）一致，改一处漏一处就热更新不了。
    // Hyper-V / WSL 会在 Windows 上划走保留端口段（每次重启可能换位置），
    // 段内的端口绑定报 EACCES。5188 是 5173 附近不常用的口，避开 Vite 默认端口和自动递增。
    // 查当前保留段：netsh interface ipv4 show excludedportrange protocol=tcp
    port: 5188,
    strictPort: true,
  },
  build: {
    target: 'es2021',
    outDir: 'dist',
    emptyOutDir: true,
  },
})
