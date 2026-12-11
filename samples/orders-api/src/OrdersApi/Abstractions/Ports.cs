namespace OrdersApi.Abstractions;

public interface IClock
{
    DateTimeOffset UtcNow { get; }
}

public interface IFileStore
{
    Task SaveAsync(string name, string content);
}

public interface IEmailSender
{
    Task SendAsync(string to, string subject, string body);
}

public interface IFeatureFlags
{
    bool IsEnabled(string flag);
}

public interface IPaymentGateway
{
    Task CaptureAsync(Guid orderId, decimal amount);
    Task RefundAsync(Guid orderId, decimal amount);
}

public interface ITaxRates
{
    Task<decimal> GetRateAsync(string country);
}

public interface IWarehouse
{
    Task<string?> ReserveAsync(string sku, int quantity);
    Task<string?> ReleaseAsync(string sku, int quantity);
}
