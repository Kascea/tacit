using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;
using OrdersApi.Abstractions;
using OrdersApi.Domain;
using OrdersApi.Services;

namespace OrdersApi.Controllers;

[ApiController]
[Authorize(Roles = "Support,Admin")]
[Route("api/orders/{orderId:guid}")]
public class RefundsController(IOrderRepository orders, PaymentService payments) : ControllerBase
{
    [HttpPost("refund")]
    public async Task<IActionResult> Refund(Guid orderId)
    {
        var order = await orders.FindAsync(orderId);
        if (order is null || order.TenantId != User.TenantId())
        {
            return Ok(new { success = false, error = "no such order" });
        }
        await payments.RefundAsync(order, order.Subtotal - order.Discount);
        return Ok(new { success = true });
    }

    [HttpGet("refund")]
    public async Task<IActionResult> GetRefund(Guid orderId)
    {
        var order = await orders.FindAsync(orderId);
        if (order is null || order.TenantId != User.TenantId())
        {
            return NotFound();
        }
        if (order.Status != OrderStatus.Refunded)
        {
            return Problem($"Order {orderId} has not been refunded.", statusCode: 409);
        }
        return Ok(new { order.Id });
    }
}
