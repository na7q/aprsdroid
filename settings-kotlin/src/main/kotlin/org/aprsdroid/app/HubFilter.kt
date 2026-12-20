package org.aprsdroid.app

import org.aprsdroid.app.settings.R

internal enum class HubFilter(val label: Int) {
    ALL(R.string.hub_filter_all),
    STATIONS(R.string.hub_filter_stations),
    OBJECTS(R.string.hub_filter_objects),
    WEATHER(R.string.hub_filter_weather),
    HEARD_MESSAGES(R.string.hub_filter_heard_messages),
    STATUSES(R.string.hub_filter_statuses)
}
