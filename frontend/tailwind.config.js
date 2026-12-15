/** @type {import('tailwindcss').Config} */
export default {
  content: ['./index.html', './src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      screens: {
        xs: '420px',
      },
      colors: {
        bg: '#080b11',
        panel: '#101622',
        panel2: '#141b29',
        line: '#1c2535',
        up: '#ff4d4f',
        down: '#00c48c',
        muted: '#77839a',
        accent: '#5a9bff',
      },
    },
  },
  plugins: [],
}
