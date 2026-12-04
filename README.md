# Zef — домашний кинотеатр (Self-hosted Media Server)

Собственный медиасервер для дома: веб-интерфейс в стиле macOS (стекло, матовость,
палитра Graphite & Terracotta, фиксированный кинематографичный фон), управление
загрузками через qBittorrent, автоматический импорт фильмов и сериалов в медиатеку,
просмотр с транскодированием на лету в отдельном сервисе (FFmpeg + HLS),
автоматические постеры каждой серии и сохранение прогресса для каждого пользователя.

## Возможности

- **Пользователи и роли**: первоначальная регистрация первого администратора,
  вход/выход, безопасные HttpOnly-сессии, CSRF-защита, стесть Argon2id.
  Администратор управляет пользователями и настройками.
- **Медиатека**: фильмы и сериалы (Сезоны → Эпизоды), постеры, метаданные,
  редактирование названия/описания/года и загрузка постеров.
- **Просмотр**: плеер на Vidstack, HLS на лету из отдельного сервиса
  `zef-transcoder` (или подготовленный HLS-пакет при выключенном транскодировании),
  перемотка по любому месту фильма, выбор аудиодорожек и субтитров, скорость,
  полный экран, продолжение просмотра и история.
- **Постеры серий**: для каждого эпизода FFmpeg извлекает собственный кадр при
  импорте (не заставка и не чёрный кадр), путь хранится в БД; постер можно
  перегенерировать из интерфейса.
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
- Transcoder: отдельный Rust/Axum-сервис с собственным FFmpeg и HLS-API.
- Frontend: Vite, React, TypeScript, Tailwind CSS, Motion, React Icons, Vidstack, hls.js.
- Развёртывание: Docker Compose (nginx + backend + transcoder), один внешний порт;
  transcoder можно вынести на другую машину.

## Структура

```
backend/     Rust API (Axum), импорт, БД, постеры, Dockerfile
transcoder/  отдельный сервис HLS-транскодирования (Rust + FFmpeg), Dockerfile
frontend/    React/Vite приложение, Dockerfile.nginx, nginx.conf
docker-compose.yml
```

## Быстрый старт (разработка)

Требуется: Rust (>=1.80), Node (>=20), FFmpeg и FFprobe, qBittorrent (опционально).

```bash
# 1) Backend (из корня проекта, чтобы он видел frontend/dist при необходимости)
cd backend
cp ../.env.example .env   # при необходимости отредактируйте
cargo run                 # слушает http://127.0.0.1:4040

# 2) Сервис транскодирования (в другом терминале)
cd transcoder
TRANSCODER_ADDR=127.0.0.1:4041 cargo run
# для живой проверки: curl http://127.0.0.1:4041/healthz

# 3) Frontend (в третьем терминале)
cd frontend
npm install
npm run dev               # http://localhost:5173 (проксирует /api на backend)
```

Чтобы включить транскодирование на лету в локальном запуске, поставьте в `.env`
(или `backend/.env`) `transcode=true`, `local_transcode=true`; при необходимости
укажите `TRANSCODER_LOCAL_URL=http://127.0.0.1:4041`. При выключенном
`transcode=false` используется прежний механизм: подготовленный при импорте HLS
или Direct Play.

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
| `QBITTORRENT_PATH_MAP` | — | Соответствие путей `FROM=TO` (через `;`), когда qBittorrent и Zef видят разные ФС |
| `ZEF_IMPORT_CLEANUP_DAYS` | `0` | Срок хранения добавленной через Zef загрузки после импорта (дни; `0` — не удалять) |
| `ZEF_HTTP_PORT` | `1091` | Внешний порт nginx в Docker Compose |
| `transcode` | `false` | Глобальный выключатель транскодирования на лету (отдельный сервис) |
| `local_transcode` | `true` | `true` — сервис на той же машине, что и backend; `false` — удалённый |
| `server_transcode` | — | IP/хост удалённого сервиса (при `local_transcode=false`) |
| `TRANSCODER_PORT` | `4041` | Порт API сервиса транскодирования |
| `TRANSCODER_LOCAL_URL` | `http://127.0.0.1:4041` | Явный URL локального сервиса (в Docker — `http://transcoder:4041`) |
| `TRANSCODER_TOKEN` | — | Общий секрет backend ↔ transcoder (необязательно, но рекомендуется) |
| `ZEF_INTERNAL_BASE_URL` | `http://127.0.0.1:<порт backend>` | Адрес backend, доступный **сервису** для чтения исходного файла |
| `ZEF_INTERNAL_TOKEN` | случайный | Стабильный capability-токен внутреннего source-эндпоинта |
| `TRANSCODER_MAX_JOBS` | `4` | Максимум одновременных сессий (используется сервисом/Compose) |
| `TRANSCODER_MAX_CONCURRENT_ENCODES` | `3` | Максимум одновременных процессов FFmpeg |
| `TRANSCODER_IDLE_SECONDS` | `120` | Завершение сессии без запросов сегментов |
| `TRANSCODER_SEGMENT_SECONDS` | `6` | Длина HLS-сегмента живого транскодирования |
| `TRANSCODER_JOB_CACHE_MB` | `2048` | Ограничение кэша сегментов на сессию |

Параметры qBittorrent и транскодирования можно менять в интерфейсе. Путь данных
задаётся при запуске, чтобы БД и медиатека всегда оставались в одной директории.
Пароль qBittorrent наружу не передаётся.

## Запуск в Docker

Внутри сети запускаются три контейнера: `backend` (Rust + FFmpeg), `transcoder`
(отдельный Rust + FFmpeg, HLS на лету) и `nginx` (статический frontend + прокси
`/api`). Снаружи открыт только один порт nginx. Сервис транскодирования не
публикуется наружу; backend обращается к нему по внутренней сети, а исходные
файлы сервис забирает через внутренний Range-эндпоинт backend.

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
docker build -f transcoder/Dockerfile -t zef-transcoder .
docker build -f frontend/Dockerfile.nginx -t zef-nginx .
```

### Транскодирование на лету: режимы

`.env` задаёт три режима:

1. **Выключено** (`transcode=false`) — используется существующий механизм:
   подготовленный при импорте HLS-пакет, а для совместимых MP4 — Direct Play.
2. **Локально** (`transcode=true`, `local_transcode=true`) — backend обращается
   к локальному сервису (`TRANSCODER_LOCAL_URL`, по умолчанию
   `http://127.0.0.1:4041`; в Compose — `http://transcoder:4041`).
3. **Удалённо** (`transcode=true`, `local_transcode=false`,
   `server_transcode=192.168.0.100`) — backend обращается к сервису по указанному
   адресу.

При включённом транскодировании сервер сам выбирает поток для плеера и сообщает
это в `/api/player/{film|episode}/{id}/playback` (`playback_engine`,
`transcode_mode`, `transcode_error`). Если удалённый сервис недоступен, плеер
прозрачно откатывается на подготовленный HLS или Direct Play — с понятной
причиной в технической диагностике.

**Удалённый сервис.** На второй машине запустите тот же образ:

```bash
docker run -d --name zef-transcoder --restart unless-stopped   -p 4041:4041   -e TRANSCODER_TOKEN='секрет'   -e TRANSCODER_MAX_JOBS=4   -e TRANSCODER_MAX_CONCURRENT_ENCODES=3   -v zef-transcode-cache:/var/lib/zef-transcoder   zef-transcoder
```

На машине с backend:

```env
transcode=true
local_transcode=false
server_transcode=192.168.0.100
TRANSCODER_TOKEN=секрет
# Адрес backend, доступный со второй машины (не 127.0.0.1!)
ZEF_INTERNAL_BASE_URL=http://192.168.0.50:4040
```

Backend должен быть доступен с машины transcoder по `ZEF_INTERNAL_BASE_URL`
(порт 4040 либо опубликованный nginx, например `http://192.168.0.50:1091`).
Общий сетевой диск **не требуется**: исходный файл передаётся по HTTP с
поддержкой Range, поэтому перемотка работает и на удалённом сервисе.

В режиме `local_transcode=false` контейнер `transcoder` из Compose не нужен:
его можно не запускать (`docker compose up -d backend nginx`) или остановить.
Токен внутреннего source-эндпоинта передаётся в URL и не попадает в access-log
nginx; для передачи через недоверенную сеть используйте HTTPS/VPN.

### Как устроен HLS на лету

- Плейлист — синтетический VOD-таймлайн: сразу известна полная длительность,
  поэтому перемотка доступна с первой секунды.
- Сегмент кодируется по запросу плеера (`/video/seg_00042.ts`), атомарно
  публикуется и кэшируется. Вперёд — новый сегмент, назад — повторное кодирование
  вытесненного. Полная копия фильма не создаётся.
- Видео ограничивается по высоте `MAX_TRANSCODE_RESOLUTION`, но никогда не
  увеличивается; соотношение сторон сохраняется, пиксели приводятся к квадратным.
- Аудиодорожки идут отдельными HLS-группами (`audio_0`, `audio_1`, …), текстовые
  субтитры конвертируются в WebVTT (`subs_0`, …) — переключение работает в плеере.
- Сессия переиспользуется при обновлении страницы (стабильный id по медиа),
  ограничена `TRANSCODER_MAX_JOBS`, а FFmpeg — `TRANSCODER_MAX_CONCURRENT_ENCODES`.
- Без запросов дольше `TRANSCODER_IDLE_SECONDS` FFmpeg завершается, временные
  сегменты удаляются. Кэш сессии ограничен `TRANSCODER_JOB_CACHE_MB`.
- Активные сессии и их остановка доступны в **Настройки → Хранилище → Сервис
  транскодирования** (и через API `/api/transcoder/status`).

## Развёртывание на VPS (nginx + certbot)

Проект уже разворачивается в Docker: внутренний nginx проксирует запросы между
фронтендом и бэкендом. На хосте достаточно **отдельного nginx**, который
принимает трафик с вашего домена и перенаправляет его в контейнер. Файл —
`deploy/nginx-zef.conf` (нужно указать только домен).

1. **Запустите проект в Docker:**

   ```bash
   cp .env.example .env   # задайте DATA_DIR и при необходимости ZEF_HTTP_PORT
   docker compose up -d --build
   ```

   Приложение доступно на `http://localhost:1091` (порт из `ZEF_HTTP_PORT`).

2. **Настройте хост-nginx:** скопируйте `deploy/nginx-zef.conf` в
   `/etc/nginx/sites-available/zef`, замените `__DOMAIN__` на ваш домен и,
   если меняли порт, укажите его в `proxy_pass http://127.0.0.1:1091`.

   ```bash
   sudo cp deploy/nginx-zef.conf /etc/nginx/sites-available/zef
   # отредактируйте server_name __DOMAIN__ → ваш домен
   sudo ln -s /etc/nginx/sites-available/zef /etc/nginx/sites-enabled/zef
   sudo nginx -t && sudo systemctl reload nginx
   ```

3. **Выпустите SSL-сертификат** — certbot сам добавит TLS-блок
   и редирект http → https:

   ```bash
   sudo certbot --nginx -d ваш-домен
   ```

> Хост-nginx просто проксирует запросы в контейнер; TLS добавляет `certbot --nginx`
> автоматически, без ручного прописывания сертификатов.

## Структура хранилища

```
data/
├── films/          {film_uuid}.mp4/.mkv/... + {uuid}.hls/
├── serials/        {series_uuid}/Season 01/{episode_uuid}.mkv + {uuid}.hls/
├── downloads/
├── cache/transcoding/   HLS-сегменты (legacy-кэш)
└── posters/        постеры фильмов/сериалов и episode-*.jpg для серий
```

HLS-сегменты живого транскодирования лежат вне медиатеки — в служебном каталоге
сервиса (`/var/lib/zef-transcoder` в Docker, named volume `transcode-cache`).

Имена файлов — UUID; оригинальные имена и метаданные хранятся в базе. При импорте
используются hardlink (или копирование), исходные файлы загрузки не удаляются, чтобы
не нарушать раздачу qBittorrent.

### Поиск файлов загрузки при импорте

`save_path`/`content_path` приходят от qBittorrent и описывают ФС **в его
контейнере/системе** — внутри Zef такой путь может не существовать. Импортёр
проверяет по очереди и логирует каждый вариант:

1. `content_path` как есть (файл для одиночного торрента, папка для многого);
2. тот же путь, переписанный через соответствие путей;
3. `save_path` + имя торрента (для старых qBittorrent без `content_path`);
4. документированная раскладка `data/downloads/…` (та же относительная позиция).

Если ни один вариант не найден, импорт завершается ошибкой со списком
проверенных путей. Когда каталоги смонтированы по-разному (частый случай:
qBittorrent на хосте, Zef в Docker), задайте соответствие `FROM=TO` в
**Настройки → qBittorrent** или переменной `QBITTORRENT_PATH_MAP`
(например `/downloads=/app/data/downloads`).

### Автоочистка загрузок

Файлы импортируются в библиотеку **копией** (а не hardlink), если загрузку
добавил Zef, — поэтому после импорта источник можно удалить, чтобы
освободить место на диске qBittorrent. Zef автоматически удаляет торрент и
его файлы из qBittorrent, когда выполнены **все** условия:

- загрузку добавил **Zef** (в qBittorrent ей присвоен тег `zef`; торренты,
  добавленные вручную, никогда не удаляются);
- импорт **прошёл успешно** (файлы проверены и скопированы в библиотеку);
- включён срок хранения и он истёк.

Срок задаётся в **Настройки → qBittorrent → «Хранить загрузку после импорта,
дней»** (или `ZEF_IMPORT_CLEANUP_DAYS`; `0` — никогда не удалять). Проверка
выполняется фоновой задачей раз в час. На странице «Загрузки» также есть
кнопка **«Удалить с диска»** для немедленного удаления конкретной загрузки
без ожидания срока (только для добавленных Zef и успешно импортированных).
Удаление не затрагивает файлы в самой библиотеке Zef.

## API (основные группы)

- `/api/auth` — статус, setup, login, logout
- `/api/users` — управление пользователями (admin)
- `/api/films`, `/api/serials` — медиатека, метаданные, постеры
- `/api/watch` — прогресс просмотра, «продолжить», следующий эпизод
- `/api/downloads` — загрузки qBittorrent и импорт
- `/api/player` — playback-info, подготовленный HLS, live-HLS прокси, Range-стриминг
- `/api/transcoder` — статус сервиса и активных сессий, остановка (admin)
- `/api/internal` — приватный source-эндпоинт для transcoder (capability token)
- `/api/settings`, `/api/system` — настройки (admin) и состояние сервисов

Все изменяющие запросы требуют CSRF-токен (заголовок `X-CSRF-Token`), получаемый
при входе.

## Безопасность

- Argon2id для паролей, HttpOnly/SameSite куки.
- Проверка прав на backend (admin/пользователь).
- Защита от path traversal при работе с файлами и постерами.
- Секреты (пароль qBittorrent) не логируются и не уходят на frontend.

## Постеры серий

При импорте сериала для каждого эпизода FFmpeg извлекает кадр из самого видео:
несколько окон после заставки прогоняются через фильтр `thumbnail`, кадр
проверяется по средней яркости (чёрные/затемнённые отбрасываются). Результат
сохраняется в `data/posters/episode-<uuid>.jpg`, путь — в `episodes.poster_path`.
Страница сериала показывает карточки с постером, номером сезона/серии, названием,
длительностью и прогрессом; при отсутствии постера рисуется заглушка.

Перегенерация (только администратор):

- кнопка на карточке серии — `POST /api/serials/{id}/episodes/{episode_id}/poster`;
- «Постеры серий» в шапке сезона — `POST /api/serials/{id}/posters`
  (создаёт отсутствующие; `{"force": true}` пересоздаёт все).

## Проверка после запуска

```bash
# сервис транскодирования
curl http://127.0.0.1:4041/healthz

# playback-info (нужна сессия/куки) должен вернуть playback_engine=transcode
curl -b cookies.txt http://127.0.0.1:4040/api/player/film/<id>/playback

# активные сессии
curl -b cookies.txt http://127.0.0.1:4040/api/transcoder/status
```

Если `playback_engine` остаётся `prepared_hls`/`direct` при `transcode=true`,
посмотрите `transcode_error` в ответе playback-info и журнал backend: чаще всего
это недоступный `server_transcode` или `ZEF_INTERNAL_BASE_URL`, указывающий на
`127.0.0.1` при удалённом сервисе.
