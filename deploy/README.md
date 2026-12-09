# Zef — развёртывание на двух серверах

Схема:

```
                          zef.r-o-o-t.net (host-nginx, certbot)
                                     │
        ┌────────────────────────────▼───────────────────────────┐
        │  СЕРВЕР 1 — 192.168.0.102                              │
        │  docker compose (deploy/server1):                      │
        │    nginx ──► backend ──► qbittorrent                   │
        │       ▲          │                                     │
        └───────┼──────────┼─────────────────────────────────────┘
                │          │  HTTP: 4041 (транскодер тянет исходники
                │          │         через 192.168.0.102:1091)
        ┌───────┼──────────▼─────────────────────────────────────┐
        │  СЕРВЕР 2 — 192.168.0.116                              │
        │  docker compose (deploy/server2):                      │
        │    zef-transcoder (FFmpeg + HLS)                       │
        └────────────────────────────────────────────────────────┘
```

Общий файловый доступ **не нужен**: транскодер забирает исходник по HTTP
с capability-токеном (`/api/internal/*`, Range-запросы — перемотка работает),
а готовый артефакт backend скачивает по манифесту.

Требования на обоих серверах: Docker + плагин docker compose, git.
Клонируется один и тот же репозиторий — сборка идёт на месте.

```bash
sudo apt-get install -y docker.io docker-compose-v2 git   # Debian/Ubuntu
sudo usermod -aG docker $USER && newgrp docker            # без sudo
```

---

## Шаг 0 — секреты (один раз, локально)

```bash
openssl rand -hex 32   # → TRANSCODER_TOKEN   (одинаков для обоих серверов)
openssl rand -hex 32   # → ZEF_INTERNAL_TOKEN (только сервер 1)
```

## Сервер 1 — backend + frontend + qBittorrent

```bash
git clone https://github.com/Taiidzy/Zef.git
cd Zef/deploy/server1

cp .env.example .env
vi .env        # вставьте оба секрета; DATA_DIR, TZ — при необходимости

sudo mkdir -p /srv/zef/data   # DATA_DIR должен существовать до первого старта

docker compose up -d --build  # сборка backend + nginx + qbittorrent
```

### Настройка qBittorrent (один раз)

Web UI слушает только `127.0.0.1:8080` — подключитесь по SSH-туннелю:

```bash
ssh -L 8080:127.0.0.1:8080 <user>@192.168.0.102
# затем в браузере: http://127.0.0.1:8080  (логин admin / adminadmin,
# если пароль другой — смотрите docker compose logs qbittorrent)
```

1. **Настройки → Веб-интерфейс** — смените пароль; впишите его в
   `deploy/server1/.env` (`QBITTORRENT_PASSWORD`) и выполните
   `docker compose up -d backend` — либо задайте его позже в
   **Настройки → qBittorrent** внутри Zef (хранится в БД, не в .env).
2. **Настройки → Загрузки → Каталог по умолчанию** → `/downloads`
   (контейнерный путь, общий с backend — `QBITTORRENT_PATH_MAP` не нужен).
3. Порт торрентов `6881/tcp+udp` уже опубликован.

### Host-nginx + HTTPS (домен zef.r-o-o-t.net)

```bash
sudo cp deploy/server1/nginx-site.conf /etc/nginx/sites-available/zef
sudo ln -s /etc/nginx/sites-available/zef /etc/nginx/sites-enabled/zef
sudo nginx -t && sudo systemctl reload nginx
```

- **Если домен публичен** (резолвится в публичный IP этого сервера, порты
  80/443 открыты/проброшены):

  ```bash
  sudo certbot --nginx -d zef.r-o-o-t.net
  # после выпуска сертификата:
  vi .env            # ZEF_COOKIE_SECURE=true
  docker compose up -d backend nginx
  ```

- **Если домен только в LAN / без проброса** — HTTP работает и так:
  `http://zef.r-o-o-t.net` или `http://192.168.0.102:1091` напрямую,
  host-nginx не обязателен, `ZEF_COOKIE_SECURE=false`.

### Проверка сервера 1

```bash
curl -fsS http://127.0.0.1:1091/ >/dev/null && echo "frontend OK"
curl -fsS http://127.0.0.1:1091/api/auth/status && echo " backend OK"
docker compose ps        # backend, nginx, qbittorrent — running
```

Откройте сайт → страница первоначальной регистрации → создайте администратора.

## Сервер 2 — транскодер

```bash
git clone https://github.com/Taiidzy/Zef.git
cd Zef/deploy/server2

cp .env.example .env
vi .env        # TRANSCODER_TOKEN — тот же, что на сервере 1

docker compose up -d --build
```

### Файрвол (сервер 2)

К API транскодера должен обращаться **только сервер 1** (порт привязан к
IP `192.168.0.116`, это уже ограничивает прослушку; дополнительно):

```bash
sudo ufw allow from 192.168.0.102 to any port 4041 proto tcp
sudo ufw enable
```

### Проверка сервера 2 (с сервера 1)

```bash
curl -fsS http://192.168.0.116:4041/healthz && echo "transcoder OK"
```

## Сквозная проверка

1. В Zef: **Настройки → Хранилище → Сервис транскодирования** — статус
   «доступен».
2. API (нужен залогиненный curl с CSRF):

   ```bash
   curl -b cookies.txt https://zef.r-o-o-t.net/api/transcoder/status
   curl -b cookies.txt https://zef.r-o-o-t.net/api/player/film/<id>/playback
   # в ответе: "playback_engine": "transcode", "transcode_error": null
   ```

3. Откройте фильм — плеер должен пойти через транскодер; ошибки смотрите в
   `docker compose logs backend` (типично: `server_transcode`/`ZEF_INTERNAL_BASE_URL`
   указывают на 127.0.0.1, или сервер 2 не дотягивается до `192.168.0.102:1091`).

## Шпаргалка по переменным

| Где | Переменная | Значение |
|---|---|---|
| server1 | `transcode` | `true` — импорт/конвертация/просмотр идут на сервер 2 |
| server1 | `server_transcode` | `192.168.0.116` (LAN-адрес сервера 2) |
| server1 | `ZEF_INTERNAL_BASE_URL` | `http://192.168.0.102:1091` — откуда сервер 2 тянет исходники |
| server1 + server2 | `TRANSCODER_TOKEN` | один и тот же общий секрет |
| server1 | `ZEF_INTERNAL_TOKEN` | capability-токен внутреннего endpoint'а |
| server1 | `DATA_DIR` | `/srv/zef/data` — медиатека, SQLite, постеры |
| server1 | `ZEF_COOKIE_SECURE` | `true` только за HTTPS |

## Обновление

```bash
# на каждом сервере
cd Zef && git pull
cd deploy/server1 && docker compose up -d --build   # или server2
```

При `transcode=true` недоступность сервера 2 **не даёт тихого отката** на
локальный FFmpeg: импорт/конвертация падают с ошибкой (так задумано —
администратор явно выбрал внешний транскодер), а просмотр откатывается на
подготовленный HLS с указанием причины в диагностике плеера.
