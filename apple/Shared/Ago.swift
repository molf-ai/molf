import Foundation

let appLocale = Locale(identifier: Bundle.main.preferredLocalizations.first ?? "en")

func ago(_ date: Date, now: Date, style: RelativeDateTimeFormatter.UnitsStyle = .short) -> String {
    let formatter = RelativeDateTimeFormatter()
    formatter.locale = appLocale
    formatter.dateTimeStyle = .named
    formatter.unitsStyle = style
    return formatter.localizedString(for: min(date, now), relativeTo: now)
}
