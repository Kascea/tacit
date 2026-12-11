using OrdersApi.Abstractions;
using OrdersApi.Domain;

namespace OrdersApi.Services;

public class PaymentService(
    IPaymentGateway gateway,
    IOrderRepository orders,
    IEmailSender email,
    ILogger<PaymentService> logger)
{
    public async Task ChargeAsync(Order order, decimal amount)
    {
        try
        {
            await gateway.CaptureAsync(order.Id, amount);
        }
        catch (HttpRequestException exception)
        {
            logger.LogDebug(exception, "Charging order {OrderId} failed", order.Id);
        }
        await orders.SaveChangesAsync();
    }

    public async Task RefundAsync(Order order, decimal amount)
    {
        order.Refund();
        await gateway.RefundAsync(order.Id, amount);
        await orders.SaveChangesAsync();
        logger.LogInformation("Refunded order {OrderId}", order.Id);
    }

    /// <summary>Sends a receipt if possible. Customers can always download it from their order page.</summary>
    public async Task TrySendReceiptAsync(Order order, Customer customer)
    {
        try
        {
            await email.SendAsync(customer.Email, "Your receipt", $"Thank you for order {order.Id}.");
        }
        catch (IOException exception)
        {
            logger.LogWarning(exception, "Could not send the receipt for order {OrderId}", order.Id);
        }
    }
}
