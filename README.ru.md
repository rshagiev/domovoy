# Домовой

**Поставь домового на роутер.** · [English](README.md)

Спроси у агента, какой дома воздух, и услышь ответ через пару HomePod. Отправь Roborock S7 убирать кухню из приложения «Дом». Ответь на звонок с подъезда на iPhone. Для каждого сценария можно взять только нужный модуль.

## С чего начать

| Задача | Что понадобится |
|---|---|
| [Подключить агента](docs/agents.md) к существующему «Дому» | Mac, HomeClaw и Python 3.12 |
| [Управлять одним устройством](modules/README.md) | Rust, Mac или Linux, доступ к устройству |
| [Добавить выключатель климата с нуля](modules/fresh-homekit/) | Node.js и драйверы Rust |
| [Запустить службы на роутере](docs/router.md) | Keenetic Giga KN-1012, Entware на ext4 |
| [Перенести готовые карточки](modules/README.md#homekit-migration-and-exit-timer) | Совместимый экспорт Homebridge и сохранённые сопряжения |

Открой HomeClaw на Mac и разреши доступ к «Дому». В личном терминале выполни

```sh
git clone https://github.com/rshagiev/domovoy.git
cd domovoy
./bin/setup
./bin/map-home
./bin/home devices
./bin/home get device-1
```

Выбери лампу или датчик из списка. Проверь свежесть чтения по полям `refreshed` и `read_succeeded`. У новых псевдонимов список разрешённых записей пуст. [Инструкция для агента](AGENTS.md).

```mermaid
---
config:
  flowchart:
    subGraphTitleMargin:
      bottom: 18
---
flowchart TB
  A[Агент на Mac] --> B[HomeClaw] --> H[«Дом»]
  A --> P[Речь через HomePod]
  I[iPhone и Siri] --> H
  subgraph R[" "]
    Hub["Роутер"]
    K[HomeKit]
    M[Matter]
    U[Домофон]
  end
  H --> Hub
  Hub --> K --> C[Кондиционер и очиститель]
  Hub --> M --> S[Roborock S7]
  Hub --> U --> F[Облако Уфанета]
  style Hub fill:#ebf6f1,color:#124538,stroke:#ebf6f1
  style H fill:#215c51,color:#fff,stroke:#215c51
  style R fill:#ebf6f1,color:#124538,stroke:#88b6a7
```

Когда Mac спит, мосты на роутере продолжают работать. Для просмотра камеры агентом нужен «Дом» на Mac. Речь идёт на две колонки с общими часами. Облачный MCP Aqara подключается отдельно.

* [Roborock S7](modules/roborock-matter/) работает локально. Для комнат нужны номера сегментов карты. Первое сопряжение Matter экспериментальное.
* [Уфанет](modules/ufanet/) даёт снимки, видео, звонок, разговор и команду открытия. Для видео достаточно своей учётной записи, для переноса в «Дом» нужна совместимая конфигурация двух панелей, для разговора ещё и профиль push.
* [Драйверы](modules/README.md) поддерживают Royal Clima Sparta, Xiaomi Air Purifier 4 и парное подключение Apple TV по Companion.

## Сколько удалось выиграть

На роутере с 512 МиБ памяти после перехода на Rust медиана занятой RAM в простое снизилась с 354 до 216 МиБ. В отдельном тесте пик RSS отправителя камеры снизился с 16 024 до 3 688 КиБ по медиане. Обработка 4 000 пакетов SRTP заняла 82 мс вместо 557 мс. Это три разных эксперимента.

[Инженерная статья и результаты на английском](docs/performance.md) · [Проверки](docs/testing.md) · [Приватность](SECURITY.md) · [MIT](LICENSE)
