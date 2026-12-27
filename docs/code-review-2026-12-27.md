# Przegląd kodu, 27 grudnia 2026

Siedmiu recenzentów (Claude Sonnet) przeczytało wybrane części kodu na commicie `109a21419`.
**[P]** oznacza znalezisko potwierdzone potem drugim czytaniem kodu, **[Z]** tylko zgłoszone.
Żadne nie zostało odtworzone w działającej grze. Ścieżki `server/`, `world/`, `net/` i `plugins/`
są w `crates/paper-server/src/`, a `host/` w `plugin-host/host/src/main/java/io/papermc/paperrs/host/`.

## Stan po naprawach (27 grudnia 2026)

Wszystkie punkty są naprawione na lokalnym `main`, oprócz:

* **B9, częściowo:** lej czyta każdą skrzynię raz na turę, ale leje nadal są szukane co tick
  wśród wszystkich block entities.
* **D12, pominięte:** wysyłanie samych różnic mogłoby na stałe rozjechać stan gracza między
  serwerem a hostem pluginów.

Bez własnego testu regresji: A7, limit prędkości pojazdów (C2) oraz część B6, B7, B8 i D3.
Dodatkowo naprawiono: nadpisywanie nieczytelnego pliku gracza.

## A. Świat i zapis

| Nr | Waga | Miejsce | Problem | Naprawa |
| --- | --- | --- | --- | --- |
| A1 | krytyczna [P] | `world/mod.rs:563` | Błąd odczytu chunka daje `None`; chunk jest generowany od nowa i zapisany na miejscu oryginału. Tak samo lista bytów (`mod.rs:622`) i błędny wpis nagłówka (`storage.rs:92`). | Nie zapisywać pozycji, której nie udało się odczytać, albo najpierw odłożyć surowe dane na bok. |
| A2 | krytyczna [P] | `world/storage.rs:165` | Stare sektory są zwalniane przed zapisem nowych, więc chunk bywa nadpisany w miejscu; przerwanie niszczy obie wersje, a błąd zapisu może dać nakładające się wpisy. Stary `.mcc` znika przed zapisem nagłówka. | Przydzielić nowe sektory, zapisać dane, potem nagłówek, na końcu zwolnić stare. |
| A3 | poważna [P] | `world/storage.rs:891` | Nieudany zapis chunka lub bytów jest tylko logowany; `dirty` jest już `false`, a `save_all` zgłasza sukces. | Zachować w `pending`, ponawiać, zgłosić błąd. |
| A4 | poważna [P] | `world/storage.rs:590` | `DataVersion` nie jest sprawdzany; chunki sprzed 1.18 wczytują się jako puste. | Błąd dla nieobsługiwanej wersji lub braku `sections` (razem z A1). |
| A5 | krytyczna [P] | `world/entity_nbt.rs:436`, `server/entities.rs:70` | Byty bez modelu (`Other`) tracą swoje dane przy zapisie, nieczytelne są usuwane, `Passengers` nie jest czytane. | Trzymać oryginalne NBT i nakładać na nie znane pola. |
| A6 | wydajność [P] | `world/mod.rs:456,516` | Jedna kolejka FIFO chunków: ostatni gracz czeka na widoki wszystkich pozostałych. | Kolejność według odległości od najbliższego gracza lub po kolei między graczami. |
| A7 | wydajność [Z] | `world/storage.rs:1076,1104`, `world/mod.rs:570` | Blokady regionu i struktur trzymane podczas odczytu, (de)kompresji. | Kompresja i dysk poza blokadą. |
| A8 | wydajność [Z] | `crates/paper-worldgen/src/structure/mod.rs:429` | Cache startów struktur nigdy nie jest czyszczony. | Usuwać starty daleko od wczytanych chunków, dopiero po zapisie. |

## B. Przedmioty i okna

| Nr | Waga | Miejsce | Problem | Naprawa |
| --- | --- | --- | --- | --- |
| B1 | krytyczna [P] | `server/menu.rs:870`, `server/containers.rs:852` | Dwuklik (tryb 6) zbiera wynik ze slotów `Output` (handel, przecinarka, krosno, kowal, kowadło) bez zapłaty. | Pomijać `Output` poza piecem. |
| B2 | krytyczna [P] | `server/menu.rs:422` | Shift-klik przy prawie pełnym ekwipunku: część wyniku zostaje, składniki nie znikają. | Próba na kopii, zatwierdzić tylko całość. |
| B3 | krytyczna [P] | `server/menu.rs:760` | Zamiana klawiszem hotbara pomija `slot_limit`: 64 książki zaklęte w cenie jednej. | Sprawdzać limit w obie strony. |
| B4 | krytyczna [P] | `server/join.rs:347` | Przy wyjściu giną przedmioty z kursora, siatki 2x2 i otwartego okna. | Zamknąć okno przed zapisem gracza. |
| B5 | krytyczna [P] | `plugins/events.rs:897`, `server/survival.rs:1136` | Przy śmierci łupy są liczone przed zamknięciem okna, więc kursor i siatka przepadają. | Zamknąć okno przed policzeniem łupów. |
| B6 | poważna [P] | `server/entities.rs:731`, `server/machines.rs:427` | Po zdarzeniu podniesienia używany jest stary stos, choć plugin usunął lub zmienił przedmiot. | Odczytać byt ponownie po zdarzeniu. |
| B7 | poważna [Z] | `server/containers.rs:841,870` | Zmiany pluginu w `PlayerTradeEvent` są nadpisywane starą kopią slotów. | Po zdarzeniu sprawdzić okno i odczytać sloty od nowa. |
| B8 | niska [Z] | `server/machines.rs:245` | Możliwy panic, gdy plugin zniszczy cel leja w `InventoryMoveItemEvent`. | `items.get_mut(slot)`. |
| B9 | wydajność [P] | `server/machines.rs:292,324` | Zablokowany lej co tick dekoduje zawartość skrzyń; co tick przeszukiwane są wszystkie block entities. | Jeden odczyt na tick leja, lista pozycji lejów. |

## C. Zatrzymanie serwera i sieć

| Nr | Waga | Miejsce | Problem | Naprawa |
| --- | --- | --- | --- | --- |
| C1 | krytyczna [P] | `server/survival.rs:922,933,958,1507`, `server/combat.rs:82,248` | `players[&id]` lub `unwrap()` po zdarzeniu, w którym plugin mógł wyrzucić gracza: panic zatrzymuje serwer. | Pobierać gracza ponownie z `let Some(..) else`; przejrzeć wszystkie takie miejsca. |
| C2 | poważna [P] | `server/handlers.rs:322` | Brak kontroli prędkości i odległości ruchu; można też wymuszać ciągłe przebudowy widoku. | Cofać ruch ponad limit, jak vanilla („moved too quickly”), z uwzględnieniem elytry, efektów i teleportów. |
| C3 | poważna [P] | `net/play.rs:60,243` | Klient, który nie czyta, zostawia zadanie zapisu, gniazdo i do 256 MB. | Limit czasu na `write_all`, `abort()` zadania. |
| C4 | poważna [P] | `net/connection.rs:203,295` | Połączenie bez logowania przeżywa limit czasu; nieograniczona liczba zapytań o status. | Limit czasu na rozłączenie, jedno zapytanie na połączenie. |
| C5 | poważna [P] | `access.rs:98` | Plik banów, operatorów lub whitelisty z błędem składni jest nadpisywany przy następnym zapisie. | Kopia lub odmowa zapisu, zapis przez plik tymczasowy. |
| C6 | średnia [P] | `server/join.rs:19`, `net/connection.rs:455` | Limit graczy i bany nie są sprawdzane ponownie przy wejściu. | Powtórzyć sprawdzenie w `handle_join`. |
| C7 | średnia [P] | `server/join.rs:19` | Anulowane wyrzucenie przy podwójnym logowaniu zostawia dwie kopie gracza. | Usuwać starą sesję bez możliwości anulowania. |
| C8 | niska [Z] | `server/commands.rs:470` | `/tp ~nan` zapisuje pozycję NaN, a potem gubi cały zapis gracza. | Odrzucać wartości nieskończone. |
| C9 | niska [Z] | `server/handlers.rs:833` | Komenda ze znakiem nowej linii fałszuje log. | Ten sam filtr znaków co na czacie. |
| C10 | niska [Z] | `net/mod.rs:248` | Strumienie Boost omijają limit 256 MB (domyślnie wyłączone). | Liczyć je w `queued`. |

## D. Pluginy

| Nr | Waga | Miejsce | Problem | Naprawa |
| --- | --- | --- | --- | --- |
| D1 | poważna [P] | `host/event/HostEvents.java:1571`, `plugins/events.rs:556` | `setDropItems` i `setExpToDrop` w `BlockBreakEvent` są ignorowane, `BlockDropItemEvent` nie istnieje. | Zwracać i stosować oba pola, wysyłać `BlockDropItemEvent`. |
| D2 | poważna [P] | `host/event/EntityEvents.java:136` | `getItemsToKeep`, `getNewExp`, `getNewLevel`, `getNewTotalExp` są ignorowane; przedmioty przepadają. | Przesłać i zastosować. |
| D3 | poważna [P] | `host/entity/Entities.java:153` | Dane trwałe bytu są wysyłane pod stare id po ponownym wczytaniu chunka; cache `DATA` nie jest czyszczony. | Adresować po UUID, czyścić wpisy. |
| D4 | poważna [P] | `plugins/api.rs:824`, `plugins/mod.rs:193` | `updateCommands()` wysyła drzewo bez komend pluginów Javy. | Odłożyć odbudowę jako zadanie głównego wątku. |
| D5 | poważna [P] | `plugins/mod.rs:282` | Zawieszony plugin zamraża serwer, a Ctrl+C nie działa. | Drugi sygnał lub limit czasu zabija proces pluginów i zapisuje świat. |
| D6 | średnia [P] | `host/event/HostEvents.java:386` | `setYield` w zdarzeniach wybuchu jest ignorowane. | Przesłać i zastosować. |
| D7 | średnia [P] | `host/entity/HostEntityScheduler.java:26` | Zadania gracza kończą się na stałe przy śmierci. | Dla graczy kończyć dopiero po wyjściu. |
| D8 | średnia [P] | `plugins/events.rs:667` | Pluginy w Ruście nie dostają czatu. | Wywołać `native::fire`. |
| D9 | niska [Z] | `host/entity/HostPlayer.java:76` | Uprawnienia nie są czyszczone po wyjściu gracza. | `clearPermissions()` w `markOffline()`. |
| D10 | niska [Z] | `host/event/HostEvents.java:1614` | `PlayerMoveEvent.setTo` do innego świata przenosi w bieżącym. | Teleport do właściwego świata. |
| D11 | wydajność [P] | `plugin-host/.../CraftServer.java:269` | Każde `send` unieważnia pamięć podręczną bytów i bloków. | Nie zwiększać `epoch` dla wywołań, które nic nie zmieniają. |
| D12 | wydajność [Z] | `plugins/events.rs:37` | Pełny stan gracza jest wysyłany przy każdej zmianie. | Wysyłać tylko zmienione pola. |

## Czego nie sprawdzono

`paper-compat` (większość tłumaczeń starych wersji), redstone i płyny w `world/block_updates/`,
duża część `paper-worldgen`, `server/{scoreboard,recipes,farming,weather,portals}.rs` oraz
w pluginach `host/item`, `host/command` i `host/registry`.
