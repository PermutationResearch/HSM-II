// SPDX-License-Identifier: UNLICENSED
pragma solidity 0.8.30;

/// Minimal interfaces, ABI-compatible with deployed Uniswap v4-core and v3-core.
/// `Currency` and `IHooks` are plain addresses at the ABI level.
struct PoolKey {
    address currency0;
    address currency1;
    uint24 fee;
    int24 tickSpacing;
    address hooks;
}

struct SwapParams {
    bool zeroForOne;
    /// v4-core: negative = exact input, positive = exact output.
    int256 amountSpecified;
    uint160 sqrtPriceLimitX96;
}

interface IPoolManager {
    function unlock(bytes calldata data) external returns (bytes memory);
    function swap(PoolKey memory key, SwapParams memory params, bytes calldata hookData) external returns (int256);
    function sync(address currency) external;
    function settle() external payable returns (uint256);
    function take(address currency, address to, uint256 amount) external;
}

interface IUniswapV3Pool {
    function token0() external view returns (address);
    /// v3-core: positive amountSpecified = exact input, negative = exact output.
    function swap(address recipient, bool zeroForOne, int256 amountSpecified, uint160 sqrtPriceLimitX96, bytes calldata data)
        external
        returns (int256 amount0, int256 amount1);
}

interface IERC20Minimal {
    function balanceOf(address account) external view returns (uint256);
    function transfer(address to, uint256 amount) external returns (bool);
}

/// @notice Atomic two-pool arbitrage for one token against one quote currency
/// (e.g. a Robinhood stock token against USDG). Buys `tokenAmount` on the cheap
/// pool and sells the same amount on the expensive pool inside one
/// `PoolManager.unlock`, so a route needs no inventory: the v4 leg's credit funds
/// the other leg and the net is settled before the transaction ends. The call
/// reverts unless the quote-currency balance grows by at least `minProfit`.
/// @dev At least one leg must be v4. Native-currency pools are unsupported.
contract PoolArbExecutor {
    error NotOwner();
    error NotPoolManager();
    error UnexpectedCallback();
    error Expired();
    error UnsupportedRoute();
    error Unprofitable();
    error InsufficientProfit(uint256 profit, uint256 minProfit);
    error TransferFailed();

    struct Leg {
        bool isV4;
        /// v3 pool address (ignored for v4 legs).
        address v3Pool;
        /// v4 pool key (ignored for v3 legs).
        PoolKey key;
    }

    struct Route {
        address quote;
        address token;
        /// Token amount bought on `buy` and sold on `sell`, in raw units.
        uint256 tokenAmount;
        Leg buy;
        Leg sell;
        uint256 minProfit;
        /// Latest `block.timestamp` this route may land at; stale signals must not
        /// execute. A timestamp, not a block number: on Arbitrum chains
        /// `block.number` returns an L1 block estimate, not the L2 block.
        uint256 deadline;
    }

    uint160 internal constant MIN_SQRT_PRICE_LIMIT = 4295128739 + 1;
    uint160 internal constant MAX_SQRT_PRICE_LIMIT = 1461446703485210103287273052203988822378723970342 - 1;

    address public immutable owner;
    IPoolManager public immutable manager;

    /// The only v3 pool allowed to call `uniswapV3SwapCallback`, set per swap.
    address transient expectedV3Pool;

    constructor(address owner_, IPoolManager manager_) {
        owner = owner_;
        manager = manager_;
    }

    function execute(Route calldata route) external returns (uint256 profit) {
        if (msg.sender != owner) revert NotOwner();
        if (block.timestamp > route.deadline) revert Expired();
        if (!route.buy.isV4 && !route.sell.isV4) revert UnsupportedRoute();
        uint256 before = IERC20Minimal(route.quote).balanceOf(address(this));
        manager.unlock(abi.encode(route));
        uint256 afterBalance = IERC20Minimal(route.quote).balanceOf(address(this));
        if (afterBalance <= before) revert Unprofitable();
        profit = afterBalance - before;
        if (profit < route.minProfit) revert InsufficientProfit(profit, route.minProfit);
    }

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        if (msg.sender != address(manager)) revert NotPoolManager();
        Route memory route = abi.decode(data, (Route));
        uint256 amount = route.tokenAmount;
        if (route.sell.isV4 && route.buy.isV4) {
            // Both legs in the manager: token deltas cancel, quote nets to the edge.
            int256 quoteIn = _v4Swap(route.sell.key, route.token, route.quote, true, -int256(amount));
            int256 quoteOut = _v4Swap(route.buy.key, route.token, route.quote, false, int256(amount));
            int256 net = quoteIn + quoteOut;
            if (net <= 0) revert Unprofitable();
            manager.take(route.quote, address(this), uint256(net));
        } else if (route.sell.isV4) {
            // Sell token on v4 first (owe token, credited quote), then buy exactly
            // that token on v3, delivered straight to the manager to settle the debt.
            int256 quoteCredit = _v4Swap(route.sell.key, route.token, route.quote, true, -int256(amount));
            if (quoteCredit <= 0) revert Unprofitable();
            manager.take(route.quote, address(this), uint256(quoteCredit));
            manager.sync(route.token);
            _v3Swap(route.buy.v3Pool, route.quote, route.token, address(manager), -int256(amount));
            manager.settle();
        } else {
            // Buy token on v4 first (owe quote, credited token), sell it on v3,
            // then repay the manager's quote from the proceeds.
            int256 quoteDebt = _v4Swap(route.buy.key, route.token, route.quote, false, int256(amount));
            if (quoteDebt >= 0) revert UnsupportedRoute();
            manager.take(route.token, address(this), amount);
            _v3Swap(route.sell.v3Pool, route.token, route.quote, address(this), int256(amount));
            uint256 debt = uint256(-quoteDebt);
            if (debt > IERC20Minimal(route.quote).balanceOf(address(this))) revert Unprofitable();
            manager.sync(route.quote);
            _pay(route.quote, address(manager), debt);
            manager.settle();
        }
        return "";
    }

    function uniswapV3SwapCallback(int256 amount0Delta, int256 amount1Delta, bytes calldata data) external {
        if (msg.sender != expectedV3Pool) revert UnexpectedCallback();
        expectedV3Pool = address(0);
        address tokenIn = abi.decode(data, (address));
        uint256 owed = uint256(amount0Delta > 0 ? amount0Delta : amount1Delta);
        // Without inventory, owing more than we hold means the route lost money.
        if (owed > IERC20Minimal(tokenIn).balanceOf(address(this))) revert Unprofitable();
        _pay(tokenIn, msg.sender, owed);
    }

    /// Withdraws profit or stray balances.
    function sweep(address token, address to, uint256 amount) external {
        if (msg.sender != owner) revert NotOwner();
        _pay(token, to, amount);
    }

    /// Swaps on a v4 pool and returns the caller's quote-currency delta
    /// (positive = credited by the manager, negative = owed to it).
    function _v4Swap(PoolKey memory key, address token, address quote, bool sellToken, int256 amountSpecified)
        private
        returns (int256 quoteDelta)
    {
        if (key.currency0 == address(0)) revert UnsupportedRoute();
        bool tokenIs0 = key.currency0 == token;
        if (!tokenIs0 && key.currency1 != token) revert UnsupportedRoute();
        if ((tokenIs0 ? key.currency1 : key.currency0) != quote) revert UnsupportedRoute();
        // Selling the token swaps token -> quote.
        bool zeroForOne = sellToken == tokenIs0;
        int256 delta = manager.swap(
            key,
            SwapParams({
                zeroForOne: zeroForOne,
                amountSpecified: amountSpecified,
                sqrtPriceLimitX96: zeroForOne ? MIN_SQRT_PRICE_LIMIT : MAX_SQRT_PRICE_LIMIT
            }),
            ""
        );
        // BalanceDelta packs amount0 in the upper and amount1 in the lower 128 bits.
        int128 amount0 = int128(delta >> 128);
        int128 amount1 = int128(delta);
        return tokenIs0 ? int256(amount1) : int256(amount0);
    }

    function _v3Swap(address pool, address tokenIn, address tokenOut, address recipient, int256 amountSpecified)
        private
    {
        bool zeroForOne = tokenIn < tokenOut;
        expectedV3Pool = pool;
        IUniswapV3Pool(pool).swap(
            recipient,
            zeroForOne,
            amountSpecified,
            zeroForOne ? MIN_SQRT_PRICE_LIMIT : MAX_SQRT_PRICE_LIMIT,
            abi.encode(tokenIn)
        );
        // A callback that never ran leaves the guard armed; clear it either way.
        expectedV3Pool = address(0);
    }

    function _pay(address token, address to, uint256 amount) private {
        (bool ok, bytes memory result) =
            token.call(abi.encodeWithSelector(IERC20Minimal.transfer.selector, to, amount));
        if (!ok || (result.length != 0 && !abi.decode(result, (bool)))) revert TransferFailed();
    }
}
