# Zef — домашний кинотеатр (Self-hosted Media Server)

Собственный медиасервер для дома: веб-интерфейс в стиле macOS (стекло, матовость,
палитра Graphite & Terracotta, фиксированный кинематографичный фон), управление
загрузками через qBittorrent, автоматический импорт
фильмов и сериалов в медиатеку, просмотр с транскодированием на лету (FFmpeg +
HLS) и сохранением прогресса для каждого пользователя.

## Возможности

- **Пользователи и роли**: первоначальная регистрация первого администратора,
  вход/выход, безопасные HttpOnly-сессии, CSRF-защита, стесть Argon2id.
  Администратор управляет пользователями и настройками.
- **Медиатека**: фильмы и сериалы (Сезоны → Эпизоды), постеры, метаданные,
  редактирование названия/описания/года и загрузка постеров.
- **Просмотр**: плеер на Vidstack, выбор качества (Original/1080p/720p/480p/360p),
  транскодирование на лету в HLS через FFmpeg, перемотка, скорость, полный экран,
  продолжение просмотра и история.
- **Загрузки**: интеграция с qBittorrent (magnet, torrent-файлы, пауза/возобновление/
  удаление), отслеживание прогресса, автозампорт завершённых загрузок с определением
  типа контента и ручным режимом импорта.
- **Выборочное скачивание**: просмотр списка файлов торрента и исключение ненужных
  файлов (sample, субтитры, лишние эпизоды) до/во время загрузки.
- **PWA**: установка на домашний экран iOS/Android (manifest, standalone, иконки),
  Service Worker кэширует только статическую оболочку — приватные данные и
  видеопотоки никогда не кэшируются.
- **Мобильная версия**: нижняя навигация, компактная шапка, safe-area для
  Dynamic Island/системных индикаторов; основной контейнер не прокручивается —
  собственную прокрутку имеет только центральная область.

## Технологии

- Backend: Rust, Axum, Tokio, SQLx + SQLite, Serde, Argon2, FFmpeg/FFprobe.
- Frontend: Vite, React, TypeScript, Tailwind CSS, Motion, React Icons, Vidstack, hls.js.
- Развёртывание: Docker Compose (nginx + backend), один внешний порт.

## Структура

```
backend/     Rust API (Axum), миграции SQL, Dockerfile
frontend/    React/Vite приложение, Dockerfile.nginx, nginx.conf
docker-compose.yml
```

## Быстрый старт (разработка)

Требуется: Rust (>=1.80), Node (>=20), FFmpeg and FFprobe, qBittorrent (опционально).

```bash
# 1) Backend
cd backend
cp .env.example .env   # при необходимости отредактируйте
cargo run              # слушает http://127.0.0.1:4040

# 2) Frontend (в другом терминале)
cd frontend
npm install
npm run dev            # http://localhost:5173 (проксирует /api на backend)
```

Откройте http://localhost:5173 — отобразится страница первоначальной регистрации
(создайте администратора).

## Конфигурация через `.env`

Все настройки backend задаются через переменные окружения (для Docker — `.env`, для локального запуска допустим `backend/.env`).
Основные:

| Переменная | По умолчанию | Описание |
|---|---|---|
| `ZEF_ADDR` | `0.0.0.0:4040` | Адрес прослушивания |
| `DATA_DIR` | `data` | Единый корень данных; SQLite: `db/zef.sqlite3` |
| `ZEF_COOKIE_SECURE` | `false` | `true` — пометить куки как Secure (за HTTPS) |
| `ZEF_SESSION_TTL_DAYS` | `30` | Время жизни сессии |
| `TRANSCODING_ENABLED` | `true` | Разрешить FFmpeg; `false` оставляет Direct Play |
| `MAX_TRANSCODE_SESSIONS` | `2` | Начальный лимит параллельных транскодирований |
| `MAX_TRANSCODE_RESOLUTION` | `1080` | Начальный предел HLS-качества |
| `ZEF_FFMPEG` / `ZEF_FFPROBE` | `ffmpeg`/`ffprobe` | Пути к бинарникам |
| `QBITTORRENT_URL` | `http://127.0.0.1:8080` | qBittorrent Web UI |
| `QBITTORRENT_USERNAME` | `admin` | Пользователь qBittorrent |
| `QBITTORRENT_PASSWORD` | — | Пароль qBittorrent |

Параметры qBittorrent и транскодирования можно менять в интерфейсе. Путь данных
задаётся при запуске, чтобы БД и медиатека всегда оставались в одной директории.
Пароль qBittorrent наружу не передаётся.

## Запуск в Docker

Внутри сети запускаются два контейнера: `backend` (Rust + FFmpeg) и `nginx`
(статический frontend + прокси `/api`). Снаружи открыт только один порт nginx.

```bash
cp .env.example .env   # при необходимости задайте DATA_DIR абсолютным путём
docker compose up -d --build
```

Приложение будет доступно на **http://localhost:1091** (порт меняется через
`ZEF_HTTP_PORT`). Данные хранятся в `${DATA_DIR}` на хосте и монтируются как
`/app/data`; Docker image не содержит пользовательских файлов. Старая база из
`ZEF_DATABASE` при первом запуске только копируется в `db/zef.sqlite3`.

Если qBittorrent работает на хосте, укажите
`QBITTORRENT_URL=http://host.docker.internal:8080` (для Linux добавлен
`extra_hosts: host.docker.internal:host-gateway`).

### Сборка вручную

```bash
docker build -f backend/Dockerfile -t zef-backend .
docker build -f frontend/Dockerfile.nginx -t zef-nginx .
```

## Развёртывание на VPS (nginx + certbot)

Альтернатива Docker — «обычный» хостинг на VPS: backend работает как служба,
фронтенд отдаёт nginx, а SSL выпускает certbot. Готовый конфиг —
`deploy/nginx-zef.conf` (в нём нужно указать только ваш домен).

1. **Соберите и разместите фронтенд:**

   ```bash
   cd frontend && npm ci && npm run build
   sudo mkdir -p /var/www/zef
   sudo cp -r dist/* /var/www/zef/
   ```

2. **Запустите backend** так, чтобы он слушал `127.0.0.1:4040`
   (например, через systemd):

   ```bash
   cd backend && cargo build --release
   ZEF_ADDR=127.0.0.1:4040 DATA_DIR=/var/lib/zef ./target/release/zef
   ```

3. **Настройте nginx:** скопируйте `deploy/nginx-zef.conf` в
   `/etc/nginx/sites-available/zef`, замените `__DOMAIN__` на ваш домен
   и включите сайт:

   ```bash
   sudo cp deploy/nginx-zef.conf /etc/nginx/sites-available/zef
   # отредактируйте server_name __DOMAIN__ → ваш домен
   sudo ln -s /etc/nginx/sites-available/zef /etc/nginx/sites-enabled/zef
   sudo nginx -t && sudo systemctl reload nginx
   ```

4. **Выпустите SSL-сертификат** — certbot сам добавит TLS-блок
   и редирект http → https:

   ```bash
   sudo certbot --nginx -d ваш-домен
   ```

> В этом сценарии прописывать SSL вручную не нужно: `certbot --nginx`
> автоматически выпустит сертификат и подключит его к конфигу.

## Структура хранилища

```
data/
├── films/          {film_uuid}.mp4/.mkv/...
├── serials/        {series_uuid}/Season 01/{episode_uuid}.mp4
├── downloads/
├── cache/transcoding/   HLS-сегменты транскодирования
└── posters/
```

Имена файлов — UUID; оригинальные имена и метаданные хранятся в базе. При импорте
используются hardlink (или копирование), исходные файлы загрузки не удаляются, чтобы
не нарушать раздачу qBittorrent.

## API (основные группы)

- `/api/auth` — статус, setup, login, logout
- `/api/users` — управление пользователями (admin)
- `/api/films`, `/api/serials` — медиатека, метаданные, постеры
- `/api/watch` — прогресс просмотра, «продолжить», следующий эпизод
- `/api/downloads` — загрузки qBittorrent и импорт
- `/api/player` — playback-info, HLS-манифесты, стриминг файлов с Range
- `/api/settings`, `/api/system` — настройки (admin) и состояние сервисов

Все изменяющие запросы требуют CSRF-токен (заголовок `X-CSRF-Token`), получаемый
при входе.

## Безопасность

- Argon2id для паролей, HttpOnly/SameSite куки.
- Проверка прав на backend (admin/пользователь).
- Защита от path traversal при работе с файлами и постерами.
- Секреты (пароль qBittorrent) не логируются и не уходят на frontend.
