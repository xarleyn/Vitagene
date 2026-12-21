//! Network controls share keys and placeholder counts across both catalogs.

macro_rules! terms {
    ($($key:literal => $en:literal, $ru:literal;)*) => {
        pub(super) const NEXUS_EN: &[(&str, &str)] = &[$(($key, $en)),*];
        pub(super) const NEXUS_RU: &[(&str, &str)] = &[$(($key, $ru)),*];
    };
}

terms! {
    "rail.nexus" => "Nexus · Local network", "Nexus · Локальная сеть";
    "palette.action.open_nexus" => "Nexus · Share world calculations over LAN", "Nexus · Расчёт мира по локальной сети";
    "nexus.title" => "Nexus · Local network", "Nexus · Локальная сеть";
    "nexus.mode.off" => "Offline", "Сеть выключена";
    "nexus.mode.host" => "Hosting", "Ведущий";
    "nexus.mode.search" => "Looking for hosts", "Поиск ведущих";
    "nexus.mode.connect" => "Connecting", "Подключение";
    "nexus.mode.worker" => "Worker", "Исполнитель";
    "nexus.start" => "One world on several computers", "Один мир на нескольких компьютерах";
    "nexus.host.title" => "This computer runs the world", "Мир запущен здесь";
    "nexus.host.detail" => "Keep playing here. Each helper computes its own region and keeps the data in memory.", "Продолжайте играть здесь. Каждый исполнитель рассчитывает свой регион и хранит его данные в оперативной памяти.";
    "nexus.host.button" => "Host this world", "Стать ведущим";
    "nexus.search.title" => "Help another computer", "Помочь другому компьютеру";
    "nexus.search.detail" => "Find a host on your network. You will need the eight-digit code shown on that computer.", "Найдите ведущий компьютер в своей сети. Для подключения понадобится код из восьми цифр с его экрана.";
    "nexus.search.button" => "Find hosts", "Найти ведущего";
    "nexus.trust" => "Only connect computers you trust. Close this panel to keep playing without disconnecting.", "Подключайте только доверенные компьютеры. Панель можно закрыть, соединение сохранится.";
    "nexus.stop.host" => "Stop hosting", "Остановить сеанс";
    "nexus.stop.search" => "Stop searching", "Остановить поиск";
    "nexus.stop.join" => "Disconnect", "Отключиться";
    "nexus.callout" => "On the other computer, open Nexus and choose Find hosts. Check the fingerprint before sharing the code.", "На другом компьютере откройте Nexus и нажмите «Найти ведущего». Сверьте отпечаток, прежде чем передать код.";
    "nexus.host.address" => "Host address", "Адрес ведущего";
    "nexus.host.code" => "Access code", "Код подключения";
    "nexus.host.wait" => "Waiting for the host to start", "Запуск ведущего компьютера";
    "nexus.discovery" => "Choose a host", "Выберите ведущего";
    "nexus.no_hosts" => "No hosts found yet. Start a session on the other computer or enter its address below.", "Пока никого не нашли. Запустите сеанс на другом компьютере или введите его адрес ниже.";
    "nexus.verify" => "Match the fingerprint shown on the host before entering its code.", "Сверьте отпечаток с экраном ведущего, затем введите код.";
    "nexus.address" => "IPv4 address and optional port", "Адрес IPv4 и необязательный порт";
    "nexus.probe" => "Find by address", "Найти по адресу";
    "nexus.code" => "Eight-digit access code", "Код из восьми цифр";
    "nexus.entered" => "{} of 8 digits entered", "Введено цифр {} из 8";
    "nexus.join" => "Connect", "Подключиться";
    "nexus.manual_error" => "Enter an IPv4 address, e.g. 192.168.1.5 or 192.168.1.5:47382.", "Укажите адрес IPv4, например 192.168.1.5 или 192.168.1.5:47382.";
    "nexus.code_error" => "Enter exactly eight digits from the host.", "Введите ровно восемь цифр с экрана ведущего.";
    "nexus.lost" => "The selected host is no longer available. Choose it again and verify the fingerprint.", "Выбранный ведущий недоступен. Выберите его заново и проверьте отпечаток.";
    "nexus.pending" => "Waiting for the host to accept this connection", "Ожидаем ответа ведущего";
    "nexus.map" => "World regions", "Регионы мира";
    "nexus.map.detail" => "Regions run left to right across the world. The fill shows compute time during the last sampling window (about 1 s).", "Полосы идут слева направо по ширине мира. Заполнение показывает долю времени в расчёте за последний замер (около 1 с).";
    "nexus.worker.detail" => "This computer keeps its assigned region in memory and receives changes from the host. Work totals cover the last second. The host shows the full map.", "Этот компьютер хранит данные своей полосы в оперативной памяти и получает изменения от ведущего. Объём работы показан за последнюю секунду. Вся карта доступна на ведущем.";
    "nexus.slot.primary" => "Host", "Ведущий";
    "nexus.slot.cover" => "Host takeover", "У ведущего";
    "nexus.slot.cover_detail" => "The host is computing this region until a new helper takes over.", "Ведущий временно рассчитывает эту полосу. Её может занять новый исполнитель.";
    "nexus.slot.sync" => "Full sync", "Синхронизация";
    "nexus.slot.update" => "Updates", "Обновления";
    "nexus.slot.ready" => "In memory", "В памяти";
    "nexus.slot.wait" => "Awaiting data", "Ждём данные";
    "nexus.slot.unassigned" => "Awaiting assignment", "Ждём назначения";
    "nexus.resident" => "Worker memory", "В памяти исполнителя";
    "nexus.updates" => "Updates in 1 s", "Обновлений за 1 с";
    "nexus.syncs" => "Full loads in 1 s", "Полных загрузок за 1 с";
    "nexus.kib" => "KiB", "КиБ";
    "nexus.mib" => "MiB", "МиБ";
    "nexus.gib" => "GiB", "ГиБ";
    "nexus.wait" => "Waiting for the first task", "Ожидание первого задания";
    "nexus.solo" => "This computer runs the whole world. Waiting for helpers to join.", "Весь мир рассчитывается на этом компьютере. Ждём подключения исполнителей.";
    "nexus.no_nodes" => "Waiting for region assignments", "Ожидание назначения регионов";
    "nexus.region" => "Region {}", "Регион {}";
    "nexus.node" => "Computer {}", "Компьютер {}";
    "nexus.local" => "This computer", "Этот компьютер";
    "nexus.tick" => "Tick {}", "Такт {}";
    "nexus.busy" => "Computing", "В расчёте";
    "nexus.latency" => "Round trip", "Обмен";
    "nexus.traffic" => "Data", "Данные";
    "nexus.vm" => "GeneVM programs", "Программы GeneVM";
    "nexus.fields" => "Grid positions", "Позиции сетки";
    "nexus.physics" => "Bodies processed", "Обработано тел";
    "nexus.us" => "µs", "мкс";
    "nexus.bytes" => "B", "Б";
}
