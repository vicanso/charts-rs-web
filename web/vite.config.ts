import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react';

// https://vitejs.dev/config/
export default defineConfig({
  plugins: [react()],
  base: "./",
  build: {
    chunkSizeWarningLimit: 1024 * 1024,
    modulePreload: {
      resolveDependencies(_filename, deps) {
        return deps.filter((dep) => !dep.includes("monaco"));
      },
    },
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (["antd", "axios", "react", "react-dom"].some(pkg => id.includes(`/node_modules/${pkg}/`))) return "common";
        },
      },
    },
  },
  server: {
    proxy: {
      "/api": {
        target: "http://127.0.0.1:5000",
      },
      "/mcp": {
        target: "http://127.0.0.1:5000",
      },
    },
  }
})
