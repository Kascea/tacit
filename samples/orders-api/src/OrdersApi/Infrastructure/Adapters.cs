using System.Globalization;
using OrdersApi.Abstractions;

namespace OrdersApi.Infrastructure;

public class SystemClock : IClock
{
    public DateTimeOffset UtcNow => DateTimeOffset.UtcNow;
}

public class ConfiguredFeatureFlags(IConfiguration configuration) : IFeatureFlags
{
    public bool IsEnabled(string flag) => configuration.GetValue<bool>($"FeatureFlags:{flag}");
}

public class TaxRatesClient(HttpClient http) : ITaxRates
{
    public async Task<decimal> GetRateAsync(string country)
    {
        var rate = await http.GetStringAsync($"/rates/{Uri.EscapeDataString(country)}");
        return decimal.Parse(rate, CultureInfo.InvariantCulture);
    }
}

/// <summary>Writes mail to a folder instead of sending it, for local development.</summary>
public class PickupFolderEmailSender(IFileStore files) : IEmailSender
{
    public Task SendAsync(string to, string subject, string body)
    {
        return files.SaveAsync($"{Guid.NewGuid()}.eml", $"To: {to}\nSubject: {subject}\n\n{body}");
    }
}
