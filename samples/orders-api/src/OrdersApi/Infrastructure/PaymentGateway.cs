using OrdersApi.Abstractions;

namespace OrdersApi.Infrastructure;

public class PaymentGateway(HttpClient http) : IPaymentGateway
{
    private const int Attempts = 3;

    public async Task CaptureAsync(Guid orderId, decimal amount)
    {
        for (var attempt = 1; ; attempt++)
        {
            try
            {
                var response = await http.PostAsJsonAsync("/charges", new { orderId, amount });
                response.EnsureSuccessStatusCode();
                return;
            }
            catch (HttpRequestException) when (attempt < Attempts)
            {
                await Task.Delay(TimeSpan.FromSeconds(attempt));
            }
        }
    }

    public async Task RefundAsync(Guid orderId, decimal amount)
    {
        for (var attempt = 1; ; attempt++)
        {
            try
            {
                using var request = new HttpRequestMessage(HttpMethod.Post, "/refunds");
                request.Headers.Add("Idempotency-Key", $"refund-{orderId}");
                request.Content = JsonContent.Create(new { orderId, amount });
                var response = await http.SendAsync(request);
                response.EnsureSuccessStatusCode();
                return;
            }
            catch (HttpRequestException) when (attempt < Attempts)
            {
                await Task.Delay(TimeSpan.FromSeconds(attempt));
            }
        }
    }
}
